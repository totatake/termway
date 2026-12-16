# Future Engineering & Architecture Roadmap

本ドキュメントは、`termway` の長期的な保守性・スケーラビリティ・堅牢性を向上させるためのアーキテクチャおよびエンジニアリング上の技術的課題（Technical Debt）と今後の改善ロードマップをまとめたものです。

---

## 1. `TermwayState` のドメイン分割（v0.6.0 実装済み）

### 背景と課題
`src/compositor/state.rs` 内の `TermwayState` 構造体は、Smithay コンポジタの要求によりイベントループの中心に配置されていましたが、初期実装では以下の多岐にわたる責務を 1 ファイル（約 1,000 行）で一括保持していました：
- **Wayland プロトコルコア**: CompositorState, XdgShellState, ShmState, XWaylandShellState
- **入力機器・Seat 管理**: SeatState, Seat, KeyboardHandle, PointerHandle
- **ウィンドウライフサイクル・管理**: Wayland サーフェス, X11 サーフェス, ManagedWindow, ポップアップ管理
- **インタラクション状態マシン**: ウィンドウの移動・リサイズ（`WindowDragState`）、最大化/最小化、タスクバー状態
- **描画・ループ制御**: `dirty` フラグ, `running` フラグ, 各種タイマー

### 実装された構造（v0.6.0）
Smithay の `delegate_*!` マクロおよび `KeyboardHandle::set_focus(&mut TermwayState)` の型制約と調和しつつ、以下のように責務を分割しました：
- **[`WindowManager`](../src/compositor/window_manager.rs) (`state.wm`)**:
  - ウィンドウ（Wayland / X11）の Z-order、アクティブ状態、ドラッグ・リサイズ状態（`WindowDragState`）、最小化/最大化、カスケード配置オフセットを Smithay の `DisplayHandle` に依存しない純粋ドメイン構造体として分離・単体テスト化。
- **プロトコルハンドラのドメイン別モジュール分割 ([`src/compositor/handlers/`](../src/compositor/handlers/mod.rs))**:
  - `handlers/compositor.rs`: `CompositorHandler`, `BufferHandler`, `ShmHandler`, `OutputHandler`
  - `handlers/xdg_shell.rs`: `XdgShellHandler`, `XdgDecorationHandler`
  - `handlers/seat.rs`: `SeatHandler`, `SelectionHandler`, `DataDeviceHandler`（OSC 52 クリップボード連携）

---

## 2. パフォーマンス最適化アーキテクチャ（v0.4.0〜v0.7.0 実装済み）

### 2.1 差分更新とダーティバンドキャッシュ（Damage Tracking & Dirty Band Caching）

#### 初期の課題
初期実装では、画面の一部（xeyes の瞳移動、エディタのカーソル点滅、時計の更新など）が変化しただけでも毎フレーム全画面（数MB）を再エンコードして送信しており、高解像度端末や SSH 接続で帯域逼迫と遅延を招いていました。

#### 実装された構造（v0.4.0〜v0.7.0）
- **32x32 タイル AVX2 差分検出 ([`DamageTracker`](../src/display/damage.rs))**: 画面を 32x32 タイルに分割し、AVX2 8 レーン並列 FNV-1a ハッシュ比較により 1080x720 画面を約 0.14〜0.20ms で走査し、無変化フレームの再エンコードを完全スキップ。
- **Sixel 6 行ダーティバンドキャッシュ ([`SixelStreamEncoder`](../src/protocol/sixel.rs))**: 6 ピクセル高の水平バンドごとに FNV-1a ハッシュをキャッシュし、変化したバンドのみを RGB332 減色・RLE 圧縮して再構築。カーソル移動や部分更新時の Sixel エンコード時間を **4.3ms → 0.34ms（92〜95% 削減）** に高速化。

### 2.2 非同期エンコードワーカーと統一 FD ポーリング（Async Pipeline & Unified Polling）

#### 初期の課題
Pixman レンダリングと画像エンコード、標準出力フラッシュがイベントループ内で同期実行されていたため、重い画面更新時に入力応答がブロックされるほか、アイドル時にも短いタイマーポーリングで CPU を消費していました。

#### 実装された構造（v0.4.0〜v0.7.0）
- **非同期ワーカースレッド分離 ([`TerminalBackend`](../src/backend/terminal.rs))**: エンコードと stdout フラッシュを専用スレッド（`termway-async-render`）へ分離。ワーカー処理中に新しいフレームが到着した場合は `pending_job` を最新フレームで上書き（Frame Dropping）し、PTY のバッファブロートを防止。
- **統一 FD ポーリング & フレームペーシング ([`TermwayCompositor`](../src/compositor/mod.rs))**: `stdin`・Wayland `ListeningSocket`・`display.backend().poll_fd()` を単一の `nix::poll` で一括監視し、アイドル時の CPU 使用率を 0% に削減。さらに `--fps`（デフォルト 30fps）に基づくフレームペーシングにより、連続コミット時の過剰な再描画を抑制。

### 2.3 ゼロアロケーション・バッファ再利用と SIMD ベクトル化

#### 初期の課題
毎フレーム数MBの `Vec<u8>` や `deflate` 状態が動的に確保・破棄され、アロケータのロック競合やキャッシュ汚染によるフレーム時間のジッターが発生していました。

#### 実装された構造（v0.5.0〜v0.7.0）
- **ゼロアロケーション・ストリーミング ([`KittyStreamEncoder`](../src/protocol/kitty.rs))**: `CompressorOxide` インスタンスの `reset()` 再利用と、Base64 エンコード結果の 4096B チャンク直接出力により、フレームごとの一時ヒープ確保を完全にゼロ化。また `TerminalBackend` の `spare_buffer` 往復により RGBA フレームバッファも完全再利用。
- **AVX2 SIMD ベクトル高速化**: `x86_64` 環境で AVX2 命令を実行時検出し、Sixel の RGB332 減色・`tzcnt` ビットマスク走査、Damage タイルハッシュ、BGRX→RGBA 変換をベクトル高速化。
- **Pixman レンダラ パス統合 ([`TermwayRenderer`](../src/compositor/renderer.rs))**: 可視ウィンドウとポップアップの逆順描画パスを整理・統合し、1080x720 フルフレーム合成を約 0.67ms に短縮。

---

## 3. レガシー X11 エンジンと Wayland コンポジタの一本化（v0.6.0 実装済み）

### 背景と課題
リポジトリ内には初期実装（v0.1.0）から以下の 2 つの独立した実行エンジンが並存していました：
1. **Smithay ベース Wayland コンポジタ** (`src/compositor/`): XWayland を内蔵し、Wayland および X11 アプリケーションを透過的に実行。
2. **レガシー X11 エンジン** (`src/engine.rs`): `Xvfb` + `openbox` + X11 SHM + `XTest` を使用して画面をキャプチャし描画する初期実装。

### 実装された構造（v0.6.0）
- `src/engine.rs`、`src/display/{xvfb,shm,cursor,clipboard}.rs`、`src/input/{mod,xtest}.rs`、および `--x11` / `--xvfb` / `--wm` オプションを廃止し、Smithay + XWayland パイプラインへ完全統合。
- `Cargo.toml` から C `libx11` / `libxtst` / `libxfixes` バインディング（`x11` クレート）への依存を削除し、純粋な Rust + Smithay 構成へ統一。

---

## 4. エラーハンドリング体系の型安全化（v0.6.0 実装済み）

### 背景と課題
パニック（`.unwrap()`）の排除は完了していましたが、エラー型の伝播において `Box<dyn std::error::Error>` や `Result<(), String>` などのアドホックな型が一部に残っていました。

### 実装された構造（v0.6.0）
- 外部依存を追加することなく、標準ライブラリの `std::error::Error` / `Display` / `From` を実装した統一エラー列挙型 [`TermwayError`](../src/error.rs)（`Io`, `NoFreeWaylandSocket`, `X11SocketDirNotWritable`, `XWayland`, `DbusSession`, `Renderer`, `ClientSpawn`, `ClientFailed`, `ConfigParse`）および `termway::Result<T>` を導入。
- コードベース内の `Box<dyn std::error::Error>` および `Result<_, String>` をすべて排除し、完全な型安全化を達成。

---

## 5. コンポジタオーケストレータのサブモジュール分割（v0.7.0 実装済み）

### 背景と課題
`src/compositor/mod.rs` に XDG 環境構築、X11 空きディスプレイ探索、テスト用シグナル処理、タスクバー生成・ヒットテスト、プロファイリング統計、スクリーンショット保存、およびメインイベントループが集約され、1,400 行を超えて肥大化していました。

### 実装された構造（v0.7.0）
単一責任の原則（SRP）に基づき、以下の機能別サブモジュールへ分割しました：
- **[`src/compositor/env.rs`](../src/compositor/env.rs)**: `ensure_xdg_runtime_dir`, `free_x11_display_candidates`, `find_xwayland_binary`, `setup_signals`, `setup_test_signals`, `log_line`
- **[`src/compositor/taskbar.rs`](../src/compositor/taskbar.rs)**: `Taskbar`, `TaskbarChip`（下部タスクバー文字列構築とクリック座標判定の純粋モジュール化）
- **[`src/compositor/profile.rs`](../src/compositor/profile.rs)**: `CompositorMetrics`（`--profile` / `TERMWAY_PROFILE=1` 時の各ステージ avg/max/p95/p99 レイテンシ集計と帯域レポート出力）
- **[`src/compositor/screenshot.rs`](../src/compositor/screenshot.rs)**: `save_screenshot`（`F12` キーおよび `SIGUSR1` による PNG キャプチャ保存）
- **[`src/compositor/window_manager.rs`](../src/compositor/window_manager.rs)**: `resize_windows`（端末リサイズ時の最大化・浮動ウィンドウ再配置ロジックの移管）

---

## 6. aarch64 ビルド & ARM NEON SIMD 対応（v0.8.0 実装済み）

### 背景と課題
ARM64 Linux（AWS Graviton、Raspberry Pi 4/5、Apple Silicon 上の Linux VM など）での利用ニーズが高まる中、これまでは x86_64 向けバイナリおよび AVX2 最適化のみが提供されており、AArch64 環境向けの公式ビルド成果物やハードウェアベクトルアクセラレーションが未対応でした。

### 実装された構造（v0.8.0）
- **ARM NEON SIMD ベクトル最適化 (`std::arch::aarch64`)**:
  - **タイル差分ハッシュ計算 (`src/display/damage.rs`)**: `uint64x2_t` 64-bit レーン並列積和演算による NEON タイルハッシュ関数 `hash_tile_neon` を実装。
  - **ピクセル色空間変換 (`src/display/framebuffer.rs`)**: 4 要素一括ロード/ストア命令 (`vld4q_u8` & `vst4q_u8`) を用いて、BGRX から RGBA へのチャンネル並べ替えと Alpha=255 付与を CPU レジスタ上で 16 ピクセル単位で瞬時に完結させる `copy_bgrx_to_rgba_neon` を実装。
  - **Sixel RGB332 減色 & 6 行バンド走査 (`src/protocol/sixel.rs`)**: `quantize_rgb332_neon`（16 ピクセル一括減色）および `encode_band_color_neon`（`vceqq_u8` + 6 行重み加算による Sixel 6-bit ASCII ベクトル直接生成）を実装。
- **Polkit Multiarch パス対応 (`src/session/mod.rs`)**:
  - Debian/Ubuntu aarch64 の multiarch 配置パス（`/usr/lib/aarch64-linux-gnu/polkit-mate/...` 等）を `KNOWN_POLKIT_AGENTS` に追加。
- **Ubuntu クロスビルド環境と CI/Release マトリクス (`.github/workflows/`, `scripts/setup_cross_aarch64.sh`)**:
  - Ubuntu 22.04 LTS ホスト上で multiarch (`arm64`) と `gcc-aarch64-linux-gnu` を設定する自動化スクリプトを提供。
  - GitHub Actions CI において QEMU user emulation による aarch64 単体テスト自動検証を追加。
  - GitHub Release において `x86_64-unknown-linux-gnu` と `aarch64-unknown-linux-gnu` のバイナリおよびチェックサムを横並びで自動生成・配布するマトリクスワークフローを構築。

---

## 7. Kitty 部分矩形プレースメント転送（v0.9.0 実装済み）

### 背景と課題
高解像度端末（1080p や 4K）において、テキストエディタのカーソル点滅や 1 文字入力といった画面ごく一部の微小更新時にも全画面のフルフレーム zlib 圧縮および Base64 転送を行っていたため、高 FPS 設定時の CPU 圧縮負荷や PTY 転送帯域が課題となっていました。

### 実装された構造（v0.9.0）
- **部分矩形プレースメント転送 (`encode_frame_into`, `encode_subimage_into`)**:
  - `DamageTracker` の汚損領域バウンディングボックスを文字セル境界へ外接スナップし、画面全体の 75% 以下の変化時は累積バウンディングボックス（$B_{\text{cand}} = B_{\text{prev}} \cup D_{\text{step}}$）として部分サブイメージ（`i=2, p=1`）を 1 パス RGB565 量子化＋zlib 圧縮して `\x1b[{row};{col}H` へダイレクト配置転送。
  - カーソル点滅や文字入力時の圧縮負荷と転送サイズを最大 99.5% 削減（1080p で 900KB → 4.2KB）。
  - サブ画像が過去に覆っていた領域を決して露出させない累積不変条件により、移動オブジェクト（`xeyes`、カーソル、ウィンドウドラッグ）の残像（Ghosting）を完全根絶。
  - スパース膨張検知（カーソル等の大移動）による適応的リベースと 1×1 透明ダミーピクセルによる非破壊中和を採用し、定点動画再生時は不要な全画面フォールバックを排除して無期限・高速な部分ストリーミングを継続。
  - **2026-12-07 改訂（[ADR-0006](adr/0006-multiple-disjoint-partial-overlays.md)）**: 単一の累積バウンディングボックス（`i=2`）を最大 8 個の互いに素なオーバーレイ（`i=2..9`）に置き換え、ダメージに触れたオーバーレイだけを再送。カーソル点滅 + 時計のシナリオで 293 KB → 858 B/フレーム、離れた 2 ウィンドウで 489 KB → 21 KB/フレーム。

---

## 8. Wayland Fractional Scale / HiDPI 制御（v0.9.0 実装済み）

### 背景と課題
4K ディスプレイや高 DPI（Retina）ターミナル環境において、等倍（1.0x）表示では GUI アプリケーションのボタン・アイコン・フォントが極小化し視認性が著しく低下していました。また、Wayland 規格における従来の整数倍スケーリング（`wl_output.scale`）のみでは、1.25x や 1.5x といった現代の一般的な HiDPI スケールファクターに正確に追従できず、ボケや座標ズレの原因となっていました。

### 実装された構造（v0.9.0）
- **Wayland Fractional Scale & Viewporter プロトコル統合**:
  - `wp_fractional_scale_v1`（`FractionalScaleManagerState` / `FractionalScaleHandler`）を実装し、クライアントに正確な推奨小数スケール値（120分の1単位）を即時通知。
  - `wp_viewporter`（`ViewporterState`）を統合し、高解像度バッファをサーフェスの論理座標サイズへアトミックにマッピング。
  - サーフェス生成・コミット時に `output.enter(surface)` と `set_preferred_scale(scale)` を行い、Wayland クライアントがネイティブな高精細描画を行えるよう制御。
- **論理座標系と物理描画座標系の分離**:
  - ウィンドウマネージャ（`WindowManager`）、ウィンドウジオメトリ、ドラッグ/リサイズ境界、最大化計算、ポインタ入力座標（SGR マウス変換）をすべて一貫して **論理座標系（Logical Coordinates）** で管理。
  - ターミナルへ出力する Pixman レンダラ（`TermwayRenderer`）および Sixel/Kitty 出力バッファは **物理ピクセル解像度（Physical Coordinates）** で保持し、`render_elements_from_surface_tree` および `draw_render_elements` に `scale` を渡してピクセルパーフェクトに合成。
  - Openbox/Fluxbox 風 SSD 装飾（タイトルバー、枠線、ボタン、アイコン、フォント位置）もスケール係数に追従して自動拡大描画。
- **CLI オプション `--scale <FACTOR>` の導入**:
  - `--scale 1.25`、`--scale 1.5`、`--scale 2.0` など（有効範囲 0.25〜4.0）を柔軟に指定可能（デフォルト: `1.0`）。

---

## 9. 端末ネイティブ体験・相互運用性の向上（v0.10.0 実装済み）

### 背景と課題
ターミナル上で GUI アプリケーションを操作する際、マウスカーソルが矢印のまま変化せずウィンドウ枠線やドラッグ可能箇所の判別が付きにくかった点、Escape キーや複雑な修飾キーの組み合わせがターミナルによって単一コードに潰れてしまう問題、および Linux デスクトップの標準的な習慣である「選択テキストの中クリック貼り付け（Primary Selection）」や「現在アクティブなアプリ名が端末タブに反映される機能」の欠如が、デスクトップネイティブ環境とのギャップとなっていました。

### 実装された構造（v0.10.0）
- **OSC 22 マウスカーソル形状同期 (`\x1b]22;<name>\x07`)**:
  - ウィンドウ境界やリサイズハンドル（`nwse-resize`）、タイトルバー（`grab`）、ボタン（`pointer`）、テキスト入力（`text`）など、ポインタ直下の GUI 要素を追跡し、ホストターミナルのマウスカーソル形状を動的に同期。
- **Kitty Keyboard Protocol プログレッシブ拡張 (`\x1b[>1u` / `\x1b[<u`)**:
  - 端末起動時に CSI u 拡張を有効化。修飾キー（Shift, Ctrl, Alt, Super）の正確な区別や、単体 Escape キーとシーケンスの遅延なき判定を実現。
- **Wayland Primary Selection & 中クリックペースト (`zwp_primary_selection_v1`)**:
  - `zwp_primary_selection_device_manager_v1` および `gtk_primary_selection` を実装し、マウスでテキストを選択するだけで Primary Selection に格納。マウス中クリックによる即時貼り付けに対応。
- **OSC 2 端末タブタイトル動的同期 (`\x1b]2;termway: <Title>\x07`)**:
  - 現在アクティブな GUI ウィンドウのタイトル（タイトルバー文字列）を検知し、ホスト端末のウィンドウ/タブタイトルにリアルタイム反映。終了時には起動前の端末タイトルをクリーンに復元。

---

## 10. SIMD 最適化 zlib エンジン (`zlib-ng`) の統合（v0.10.0 実装済み）

### 背景と課題
Kitty グラフィックスプロトコルの RFC 1950 zlib 圧縮ストリーミング（`o=z`）において、純粋 Rust 実装である `miniz_oxide` はポータブルで安全である一方、フルフレーム（1080p 等の数MB）や高エントロピーなグラデーション/動画コンテンツの圧縮においてスカラー処理のハッシュ探索ボトルネックが存在し、CPU 時間の多くを消費していました。

### 実装された構造（v0.10.0）
- **`flate2` + `zlib-rs`（`zlib-ng` Rust ポート）による SIMD 高速化**:
  - `zlib-ng` プロジェクト公式による純粋 Rust ポート `zlib-rs`（AVX-512 / AVX2 / SSE4.2 / ARM NEON 実行時自動検出対応）を `flate2` バックエンドとして統合。
  - C ツールチェーン（cmake 等）のビルド依存を持たず、クロスコンパイル（aarch64）および純粋な環境でもゼロ設定でビルド可能。
- **Cargo Feature によるデフォルト有効化 (`zlib-ng`) と Level 2 動的ハフマン最適化**:
  - `flate2`/`zlib-rs` を Level 2（動的ハフマン木＋AVX-512/AVX2/NEON ベクトル探索）で構成し、デフォルト有効化（`default = ["zlib-ng"]`）。
  - 一般的なデスクトップ GUI 画面において `miniz_oxide` 比で約 10% 小さい転送サイズを達成し、Noctty (Ghostty) の Wuffs zlib デコーダを含む全端末エミュレータで安定動作を両立。
  - `--no-default-features` を指定した場合は、最小依存の純粋 `miniz_oxide` 実装へ自動フォールバック。
- **実測パフォーマンス検証**:
  - 1080p フルフレーム高エントロピー画像（8.3MB）の圧縮において、スループット **376.2 MB/s → 516.8 MB/s（+37.4% 高速化）**、レイテンシ **22.05ms → 16.05ms（-27.2% 短縮）** を達成。
  - 通常デスクトップ GUI（800x600）において転送サイズ **18.2KB → 16.1KB（-11.5% 帯域削減）**、1080p デスクトップ GUI において **62.7KB → 57.8KB（-7.7% 帯域削減）** を達成。

---

## 11. 16-bit RGB565 色量子化 SIMD エンジンと端末安定性保護（v0.11.0 実装済み）

### 背景と課題
動画再生や高頻度描画時、端末側でのテクスチャ大量確保や一括削除エスケープシーケンス（`\x1b_Ga=d,d=a\x1b\`）によるマルチスレッド競合クラッシュ（Use-After-Free）が発生していました。また、差分オーバーレイ（`i=2`）を移動させると背後の古いベースキャンバス（`i=1`）が露出し、`xeyes` の瞳が二重に表示されるなどのゴースト現象が確認されました。

### 実装された構造（v0.11.0）
- **16-bit RGB565 色量子化 SIMD 前処理 (`quantize_rgb565`)**:
  - 4バイト RGBA32 のアライメントおよび不透明アルファ（`0xFF`）を保持したまま、色チャンネル下位ビット（R: 5bit, G: 6bit, B: 5bit）をゼロマスク。
  - AVX2（`_mm256_and_si256`）および ARM NEON（`vandq_u32`）により 1 フレーム 0.08ms で前処理し、zlib-ng 可逆圧縮効率を劇的に向上（転送サイズ 55〜60% 削減）。
- **固定画像 ID 方式（ADR-0002）と端末クラッシュ防止**:
  - `IMAGE_ID_CANVAS = 1` によるインプレース上書きを採用し、一括削除 `a=d,d=a` を廃止。Noctty / Ghostty 系ターミナルのクラッシュを根絶。
- **動的描画のゴースト根絶（全画面標準更新 & `TERMWAY_KITTY_PARTIAL` オプトイン）**:
  - ダーティ領域移動時のゴーストを排除するため、デフォルトで全画面キャンバスの直接更新を採用（16-bit 量子化により xeyes 等は 5〜15KB で超高速転送）。
  - デバッグ・ベンチマーク用オプトイン環境変数 `TERMWAY_KITTY_PARTIAL=1` を提供。
- **実測パフォーマンス検証 (YouTube 720p 2分間連続再生)**:
  - クラッシュ 0（完全安定）、描画フレームレート **3.9 FPS → 7.4 FPS（+102.8%）**、フレームドロップ率 **50.3% → 10.6%（-76.1% 減少）**、PTY 書込遅延 **137.5ms → 66.2ms（-51.8% 半減）** を実証。

---

## 12. Kitty Graphics Protocol `f=101` (JPEG) 拡張と 30fps パイプライン最適化（v0.12.0 / v0.13.0 / v0.14.0 実装済み）

### 背景と課題
Kitty グラフィックスプロトコルの標準仕様（RFC 1950 zlib 圧縮 `f=32,o=z`）はロスレス圧縮として優れた画質を提供する一方、720p/1080p 動画再生や写真・3D グラフィックなど高エントロピー画像において圧縮率の頭打ちと CPU 圧縮負荷（DEFLATE ハフマン探索）が課題となっていました。
また、公式の Noctty や Ghostty を用いた高負荷な動画連続ストリーミングでは、端末側の GPU テクスチャ管理・描画競合に起因して端末自体がクラッシュ（SIGSEGV）する既知の課題がありました。
これに対し、Kitty Graphics Protocol 独自拡張フォーマット `f=101`（Baseline JPEG）および高負荷クラッシュ対策を実装した独自拡張版の Noctty（※本家 upstream には未マージの実験的フォーク）が開発されたため、termway 側でもこの超高圧縮・超低遅延フォーマットを最大限に活用しつつ、未対応の端末（公式 Noctty、Kitty 本家、Ghostty 本家、WezTerm 等）を破壊しない後方互換性と動的フォールバックが求められました。
さらに、動画再生時のフレームレートを 20〜30fps へ引き上げるため、Wayland コンポジタのポーリング遅延解消およびエンコード演算の最適化（除算完全排除、境界判定バイパス、転送サイズ削減）を実施しました。

### 実装された構造（v0.12.0 / v0.13.0 / v0.14.0）
- **ゼロアロケーション Baseline JPEG エンコーダ (`src/protocol/jpeg.rs`)**:
  - 外部 C ライブラリや動的ヒープ確保に依存しない、純粋 Rust によるフルスクラッチの Baseline JPEG（SOF0、YCbCr 4:2:0 サブサンプリング）エンコーダを実装。
  - ITU-T T.81 / JPEG Annex K 標準量子化テーブルおよびハフマン符号化テーブルを採用。
  - Loeffler / LLM (Ligtenberg-Loeffler-Moschytz) 高速整数 1D/2D FDCT アルゴリズム（固定小数点スケーリング）による高速 DCT 変換。
  - 事前計算した固定小数点逆数乗算（`u64` 乗算＋33-bit シフト）により、量子化時のハードウェア整数除算（`idiv`）を完全排除。
  - フレームバッファ境界内の大半のブロックに対する境界クランプをバイパスする高速パスを実装。
  - `0xFF 0x00` バイトスタッフィングおよびストリーミング Base64 チャンク出力に対応。
- **コンポジタ・イベントループの 30fps 解禁と遅延ゼロ化 (`src/compositor/mod.rs`)**:
  - 描画完了時の `send_frames_surface_tree()` 直後に即座に `self.display.flush_clients()` を呼び出し、Wayland クライアントへの `wl_callback.done` 送信遅延（従来の 50ms `poll` タイムアウト待ち）を完全解消。
  - `poll_fds` に `event_loop` (calloop) を統合し、XWayland やシグナルイベントも遅延なく即時起床。
- **イベントループの 30fps クロック完全同期と並列化 (`src/compositor/mod.rs`, v0.14.0)**:
  - `clean_skips`（空コミット）発生時に `last_render_time` をリセットしないことで、ペーシング枠の空消費を根絶し直後の本番フレームを即座に描画。
  - `poll_timeout` の端数切り上げおよび 500μs サブミリ秒許容マージンにより、ミリ秒切り捨てによる「二度寝」とタイマージッターを完全解消（コンポジタ走査レート実測 29.14 fps 達成）。
  - `render()` 完了直後に `send_frames_surface_tree()` + `flush_clients()` を発行し、差分スキャン中に Wayland クライアント（Firefox）が次フレームの描画を先行開始できるようパイプラインを並列化。
- **Polkit エラーメッセージの親切化と案内改善 (`src/session/mod.rs`, `src/compositor/mod.rs`, v0.14.0)**:
  - 廃止された `--wm` オプションの記述を `sudo termway -- <command>` に修正し、`mate-polkit` も候補に追加。
  - ウィンドウ表示前に特権アプリが異常終了した際、Polkit エージェント不在時の親切なインストール手順とヒントを端末画面に自動表示。
- **Kitty プロトコル連携と透過ダミー保護 (`src/protocol/kitty.rs`)**:
  - `KittyStreamEncoder` に `use_jpeg` モードおよび品質パラメータ（`jpeg_quality: 1..=100`、デフォルト 75）を統合。
  - 全画面ストリーミングおよび部分更新矩形（`i=2, p=1`）双方で `f=101` チャンクを自動送出（JPEG 圧縮済みのため `o=z` は省略）。
  - JPEG はアルファチャンネルを持たないため、部分更新中和用の 1x1 透過ダミーピクセル（`clear_placements`）は安全に `f=32` を維持（Noctty / Kitty 双方で `f=101` 画像を `f=32` ダミーで正常に上書き可能）。
- **動的機能検知バリア & フォールバック (`src/terminal/query.rs`, `src/backend/terminal.rs`)**:
  - 端末起動時にクエリシーケンス `\x1b_Gi=32,s=1,v=1,a=q,t=d,f=101;<1x1_JPEG>\x1b\` と Primary Device Attributes (DA) バリア `\x1b[c` を連続送出。
  - 端末からの応答を受信し、`\x1b_Gi=32;OK\x1b\` を検知した場合は `f=101` JPEG モードを有効化。未対応端末やエラー応答時はタイムアウトを待つことなく安全に `f=32,o=z`（RGB565 + zlib）へ自動フォールバック。
  - 端末名（HUD やログ）に `[Kitty-JPEG]` / `[Kitty]` を区別表示。
- **環境変数および CLI フラグによる制御**:
  - `TERMWAY_KITTY_JPEG`: `1` / `true`（強制有効）、`0` / `false`（強制無効）、`auto` / 未設定（自動プローブ検知）。
  - `TERMWAY_JPEG_QUALITY`: `1..=100`（デフォルト: `75`）。
  - CLI オプション: `--jpeg`、`--no-jpeg`、`--jpeg-quality <1-100>`。
- **実測パフォーマンス検証 (YouTube 連続再生プロファイル)**:
  - コンポジタ判定クロック: **29.14 fps (目標 30 fps に完全同期)**
  - 描画成功率: **99.8% (2058/2063 フレーム描画、ドロップわずか 5 回)**
  - 実効出力フレームレート: **18.4〜19.8 fps (YouTube ソフトウェア再生の上限に追従)**
  - アイドル待機スキップ (`clean_skips`): **1,199 回（無駄なエンコード・PTY 転送を的確にスキップ）**
  - 平均エンコード時間 7.29ms、PTY 書込時間 10.50ms (合計 17.8ms、ワーカー余力 56+ fps)
  - 転送スループット: **1,009.5 KB/s (1.01 MB/s)**

---

## 13. 品質・安全性・差分パイプライン刷新 ＆ SGR-Pixels 高精度マウス追従（v0.15.0 実装済み）

### 背景と課題
コードベース全体の監査（`IMPROVEMENT_PROPOSAL.md`）および極小 UI（YouTube シークバー等）操作性の検証により、以下の課題が特定されました：
1. **Polkit エージェント未導入環境での 300ms ブロッキング**: エージェント不在時に毎ループで起動を試みスリープしていたため、特定環境で 3.3fps に低迷。
2. **端末出力 (`stdout`) への非同期競合**: ワーカー、メインスレッド（OSC 2/22）、クリップボード一時スレッド（OSC 52）が別々に `stdout` を触るため、エスケープシーケンスの混入・画面乱れの可能性。
3. **セキュリティ & リソース保護**: ウィンドウタイトル等の制御文字未サニタイズによるエスケープ注入リスク、および OSC 52 の無制限メモリ読み取りリスク。
4. **差分検出の矩形結合粗さ**: 固定 `> 16` タイルで全画面バウンディングボックスに膨張し、微小な離散変更で Sixel/Kitty の不要再エンコードが発生。
5. **国際化（CJK）表示整合性と可観測性**: 全角文字でのタスクバーチップ列ズレ、および p95 パーセンタイル集計の欠如。
6. **セル単位マウストラッキングによる極小 UI 操作性低下**: 標準 SGR 1006 は文字セル単位（10〜30px 刻み）で座標を報告するため、3〜5px 厚の YouTube シークバー等をクリックした際にセルの隙間に落ちてクリックが届かない問題。

### 実装された構造
- **ワンショット Polkit 初期化 (`src/session/mod.rs`, `src/compositor/mod.rs`)**:
  - `SessionManager::is_polkit_initialized()` を導入。エージェント不在環境でも一度判定したら以降のループで再実行・スリープせず即座にスキップ。
- **アトミック単一バッファ出力 (`src/backend/terminal.rs`)**:
  - ワーカー内部で `frame_buf: Vec<u8>` に同期開始、クリア、画像、タスクバー、オーバーレイ、HUD、同期終了をすべて結合し、単一の `write_all` でアトミック送出。
- **端末制御文字サニタイズ & OSC 52 上限保護 (`src/terminal/sanitize.rs`, `src/compositor/handlers/seat.rs`)**:
  - `sanitize_terminal_text` により ANSI/C1 制御文字を完全除去。
  - OSC 52 読み取りを `file.take(1024 * 1024)` で 1MB に厳密制限。
- **2D 隣接タイル結合 & 動的 50% 閾値 (`src/display/damage.rs`)**:
  - 行単位のランレングス結合と垂直マージによる 2D 結合アルゴリズムを実装。画面の 50% 以上が変更された場合のみ全画面バウンディングボックスへフォールバック。
- **SIMD タイルハッシュ拡散強化 (`src/display/damage.rs`)**:
  - 行インデックス `y` をハッシュアキュムレータに乗算・混合し、位置対称なピクセル反転での衝突（False Negative）を数学的に排除。
- **全角文字（CJK）カラム幅対応 & オーバーレイ一元化 (`src/terminal/sanitize.rs`, `src/compositor/taskbar.rs`)**:
  - East Asian Width に基づく全角 2 列カウント・切り詰め関数を導入。オーバーレイ定数も一元化。
- **固定バケット対数ヒストグラムによる p95 集計 (`src/compositor/profile.rs`, `src/backend/terminal.rs`)**:
  - ゼロアロケーションな固定 64 バケットにより、レンダー・エンコード・PTY 書込の p95 レイテンシを自動計測・出力。
- **SGR-Pixels (DECSET 1016h) 1px 高精度マウストラッキング (`src/terminal/raw.rs`, `src/terminal/query.rs`, `src/compositor/input.rs`, `src/compositor/mod.rs`)**:
  - 対応端末（Kitty, WezTerm, Foot, Ghostty）および環境変数・CLI フラグ（`--pixel-mouse` / `--no-pixel-mouse`, `TERMWAY_PIXEL_MOUSE=1/0`）を自動検出し、端末に DECSET 1016h を送信。
  - セル単位（10〜30px 刻み）の量子化を排除し、受信した 1-based ピクセル座標 `(col - 1, row - 1)` を Wayland ポインタへ 1px 単位でダイレクトマッピング。YouTube のシークバーなどの極小 UI を正確にクリック・ドラッグ可能に。
  - 最下行のタスクバーヒットテストもピクセル座標系に対応。

---

## 14. 端末堅牢復元・自己診断レポート ＆ 拡張プロファイル（v0.16.0 / v0.16.1 実装済み）

### 背景と課題
- Ctrl+C (SIGINT) やプロセス強制終了 (SIGTERM, SIGHUP)、または万が一の panic 発生時に、端末が raw モードのまま残ったり、同期更新モード (`\x1b[?2026h`) のままフリーズしてユーザーのシェル操作不能に陥るリスクが存在しました。
- ユーザー環境でグラフィックスプロトコルや Kitty JPEG、マウスモード、XWayland、D-Bus、Polkit エージェントの動作状況を GUI を起動せずに事前診断する手段がありませんでした。
- レイテンシ観測において p95 だけでなくテールレイテンシ (p99) の把握が必要でした。

### 実装された構造（v0.16.0）
- **シグナル安全 & パニック安全な端末復元 (`src/terminal/raw.rs`, `src/compositor/env.rs`, `src/compositor/mod.rs`)**:
  - `libc::signal` により SIGINT / SIGTERM / SIGHUP を安全に捕捉し、`EXIT_REQUESTED` アトミックフラグを設定。イベントループの `poll` 割り込みと同時にループをクリーン脱出して各 RAII `Drop` ガードを正常実行。
  - `RawModeGuard::restore()` の先頭に `\x1b[?2026l` を追加し、描画途中の強制終了でも端末が同期描画ロックされたまま固まる事態を完全防止。
  - `std::panic::set_hook` を統合し、panic 発生時にも元の termios 設定と端末復元エスケープシーケンスを即時送信。
- **端末機能自己診断レポート (`termway --query`) (`src/main.rs`)**:
  - GUI コンポジタを起動することなく、端末寸法、グラフィックスプロトコル（Kitty / Sixel）、Kitty-JPEG 対応、マウストラッキングモード（SGR-Pixels 1016h vs SGR Cell 1006h）、XWayland、D-Bus、Polkit エージェントの対応状況を標準出力に診断レポートして終了（exit 0）。
- **OSC 22 オプトアウト & FPS 環境変数 (`src/compositor/state.rs`, `src/compositor/mod.rs`)**:
  - `TERMWAY_NO_CURSOR_SHAPE`: OSC 22 カーソル形状同期を無効化。
  - `TERMWAY_FPS`: CLI 引数未指定時の環境変数デフォルトフレームレート指定（1〜240fps）。
- **p99 レイテンシヒストグラム算出 (`src/compositor/profile.rs`)**:
  - 64 バケット対数ヒストグラムを活用し、Pixman 描画・エンコード・PTY 書込の p99 レイテンシをサマリーおよび JSON 出力へ追加。

---

## 15. 完了済みマイルストーン一覧

| マイルストーン | 項目 | 優先度 | 達成効果 | ステータス |
| :--- | :--- | :---: | :--- | :--- |
| **フェーズ 1**（パフォーマンス基礎刷新） | メモリアロケーション排除（バッファ再利用）＆ 差分更新（Damage Tracking） | 最優先 | CPU負荷大幅削減、リモート/SSH時の転送量 80〜95% 削減 | **実装済み (v0.4.0)** |
| **フェーズ 2**（パイプライン非同期化） | レンダリング・エンコードのワーカースレッド分離 ＆ 最新フレーム間引き | 最優先 | 高負荷・高解像度時の入力レイテンシ削減、超低遅延応答 | **実装済み (v0.4.0)** |
| **追加最適化**（プロトコル最適化） | Kitty RFC 1950 zlib圧縮 (`o=z`) ＆ 同期更新モード (`\x1b[?2026h`) | 最優先 | Kitty転送量98%削減、チラつき・テアリングの完全解消 | **実装済み (v0.4.0)** |
| **フェーズ 3**（エンコーダ最適化） | Sixel / Kitty エンコーダ最適化（水平有界探索・ブランチレス走査・ゼロアロケーション整形） | 高 | エンコード時間短縮、バッファブロート防止 | **実装済み (v0.4.0)** |
| **フェーズ 3.5**（SIMD高速化＆UX拡張） | AVX2 SIMD命令によるDamage/Sixel/XImage高速化、動的端末リサイズ (`SIGWINCH`)、リアルタイムHUD (`--hud`)、起動時スプラッシュ (`--no-splash`) | 高 | 差分走査 0.2ms / Sixel 3.7ms 達成、端末リサイズ追従とテレメトリ可視化 | **実装済み (v0.5.0)** |
| **フェーズ 4**（モジュール構造刷新） | `TermwayState` のドメイン分割 (`WindowManager`, `handlers/{compositor,xdg_shell,seat}`) | 中 | コード可読性・拡張性の向上、単体テスト容易性 | **実装済み (v0.6.0)** |
| **フェーズ 5**（エンジン統合） | レガシー Xvfb / X11 エンジンの廃止と Smithay Wayland + XWayland コンポジタへの完全一本化 | 中 | アーキテクチャの単純化、C Xlib 依存排除、保守コスト大幅削減 | **実装済み (v0.6.0)** |
| **フェーズ 6**（エラー型安全化） | 統一エラー列挙型 `TermwayError` (`src/error.rs`) の導入と `Box<dyn Error>` / `String` エラーの完全排除 | 中 | エラー伝播の型安全化、パターンマッチによるテスト容易性向上 | **実装済み (v0.6.0)** |
| **フェーズ 7**（性能プロファイリング＆ストリームエンコーダ最適化） | パイプライン段別ベンチマーク (`tests/perf_pipeline.rs`) とランタイムプロファイラ (`--profile`) の導入、Sixel 6px ダーティバンドキャッシュ (`SixelStreamEncoder`)、Kitty ゼロアロケーション zlib リセット & Base64 ストリーミング (`KittyStreamEncoder`) | 最優先 | Sixel カーソル・部分更新レイテンシ 92〜95% 削減 (4.3ms→0.34ms)、Kitty 動的ヒープ確保ゼロ化 | **実装済み (v0.7.0)** |
| **フェーズ 8**（統一ポーリング＆フレームペーシング＆モジュール分割） | `stdin` + `listener` + `display.backend().poll_fd()` の単一 `poll` 統合によるアイドル時 CPU 0% 化、`--fps` 目標フレームレート制御、Pixman レンダラ パス統合、`src/compositor/mod.rs` のサブモジュール分割 (`env.rs`, `taskbar.rs`, `profile.rs`, `screenshot.rs`, `window_manager.rs`) | 高 | アイドル時 CPU 負荷解消、高速コミット時の過度な再描画抑制、コンポジタ可読性・保守性向上 | **実装済み (v0.7.0)** |
| **フェーズ 9**（aarch64 ビルド & ARM NEON SIMD 対応） | ARM64 Linux 向け NEON ベクトル最適化（Damage / Sixel / BGRX 変換）、Ubuntu 22.04 LTS クロスビルド環境整備、CI QEMU テスト & Release マトリクス配布 | 高 | AWS Graviton / Apple Silicon / Raspberry Pi 等でのネイティブ高速動作、x86_64/aarch64 横並びリリース配布 | **実装済み (v0.8.0)** |
| **フェーズ 10**（Kitty 部分矩形プレースメント転送） | セルスナップ外接矩形判定による Kitty 部分プレースメント転送 (`encode_frame_into`) とアトミック定期リフレッシュ | 高 | 微小更新時の zlib 圧縮負荷および帯域 99.5% 削減（1080p で 900KB→4.2KB）、高解像度端末での超低遅延応答 | **実装済み (v0.9.0)** |
| **フェーズ 11**（Wayland Fractional Scale / HiDPI 制御） | `wp_fractional_scale_v1` / `wp_viewporter` プロトコル統合、`--scale <FACTOR>` オプション、出力スケールおよびサーフェス論理/物理座標マッピング | 高 | 4K/Retina高DPI環境でのUI・フォント鮮明表示、小数倍スケール（1.25x/1.5x等）による視認性向上 | **実装済み (v0.9.0)** |
| **フェーズ 12**（端末ネイティブ体験・相互運用性の向上） | OSC 22 マウスカーソル同期、Kitty Keyboard Protocol (CSI u)、Wayland Primary Selection (中クリックペースト)、OSC 2 端末タブタイトル動的同期 | 高 | デスクトップGUIと端末の境界をシームレス化、直感的なポインタ変化・クリップボード・キーボード操作 | **実装済み (v0.10.0)** |
| **フェーズ 13**（SIMD 最適化 zlib-ng エンジン） | `flate2`/`zlib-rs` による SIMD (AVX-512/AVX2/NEON) 最適化 zlib-ng エンジン（Level 2 動的ハフマン木チューニング）のデフォルト統合（`--no-default-features` 時に純粋 miniz_oxide フォールバック） | 中 | 帯域約 10% 削減、フルフレーム圧縮スループット 2,300MB/s 超、全端末との堅牢な互換性両立 | **実装済み (v0.10.0)** |
| **フェーズ 14**（16-bit RGB565 色量子化 SIMD ＆ 端末安定性保護） | AVX2/NEON による 16-bit RGB565 色量子化前処理（圧縮サイズ 55〜60% 削減）、端末クラッシュ防止固定画像 ID 方式（ADR-0002）、動的描画ゴースト根絶（全画面標準更新 & `TERMWAY_KITTY_PARTIAL` オプトイン） | 最優先 | YouTube 2分間超連続再生ノーカット安定動作、描画FPS 2倍（3.9→7.4 FPS）、フレームドロップ 76% 激減、xeyes/ウィンドウ移動時の残像完全解消 | **実装済み (v0.11.0)** |
| **フェーズ 15**（Kitty Graphics `f=101` JPEG 拡張 ＆ 動的フォールバック） | 純粋 Rust ゼロアロケーション Baseline JPEG エンコーダ、Noctty `f=101` ストリーミング対応、クエリ＆DAバリア動的検知、未対応端末の透過 `f=32,o=z` 安全フォールバック | 高 | 動画・高エントロピー画面での圧縮率大幅向上、PTY 送信遅延短縮、全 Kitty 互換端末でのシームレス動作両立 | **実装済み (v0.12.0)** |
| **フェーズ 16**（Wayland 30fps イベントループ即時フラッシュ ＆ JPEG 高速化） | Wayland `send_frames_surface_tree` 後の即時 `flush_clients()` による 50ms ポーリング待機遅延解消、固定小数点逆数乗算（除算排除）＆境界バイパスによる JPEG エンコード高速化、デフォルト品質 75 適正化、JSON プロファイル出力 | 最優先 | 実効描画レート 2.27 倍向上（8.7 fps → 19.8 fps / 約 20 fps 達成）、無駄な待機スキップ 81% 削減、PTY 書込遅延 21.5% 短縮、フレーム当たり帯域 18.6% 削減 | **実装済み (v0.13.0)** |
| **フェーズ 17**（イベントループ 30fps 完全同期 ＆ Polkit UX 改善） | `clean_skips` タイマー保持による空振り枠浪費根絶、`poll` 切り上げ＆500μs マージンによる二度寝解消（走査レート 29.14 fps 達成）、`render()` 直後の早期フレームコールバック通知、Polkit 不在時の親切ヒント自動表示 | 高 | コンポジタ判定クロックが目標 30fps に完全同期、描画成功率 99.8%（ドロップ 0.24%）、特権 GUI ツール起動時の迷いを防止 | **実装済み (v0.14.0)** |
| **フェーズ 18**（品質・セキュリティ・差分パイプライン改善） | ワンショット Polkit 初期化による 300ms ループ遅延根絶、単一バッファアトミック `write_all`、制御文字サニタイズ & OSC 52 1MB 制限、2D 隣接タイル結合 & 50% 閾値、SIMD タイルハッシュ拡散強化、タスクバー CJK カラム幅対応、p95 レイテンシヒストグラム | 最優先 | Polkit 不在環境での 3.3fps 律速解消、stdout 競合完全排除、悪意あるエスケープ注入防御、部分更新効率向上、全角タイトル崩れ解消、p95 観測性向上 | **実装済み (v0.15.0)** |
| **フェーズ 19**（SGR-Pixels 1px 高精度マウストラッキング） | DECSET 1016h (SGR-Pixels) サポート、Kitty/WezTerm/Foot/Ghostty 自動検知、`--pixel-mouse` / `--no-pixel-mouse` CLI オプション、セル量子化を排除した 1-to-1 ピクセル座標マッピング、ピクセルモード下でのタスクバーヒットテスト | 高 | YouTube シークバーやスライダー等の極小 UI コンポーネントを 1px 単位で正確に操作可能化 | **実装済み (v0.15.0)** |
| **フェーズ 20**（シグナル/パニック端末復元・自己診断・拡張プロファイル） | SIGINT/SIGTERM/SIGHUP 受信時および panic 時の確実な端末復元・同期描画解除 (`\x1b[?2026l`)、`--query` 診断レポート、`TERMWAY_NO_CURSOR_SHAPE` オプトアウト、`TERMWAY_FPS`、p99 レイテンシヒストグラム算出 | 最優先 | 異常終了・強制終了時の端末ハング・同期ロック完全防止、端末機能の事前診断、特定環境での OSC 22 競合防止、p99 テールレイテンシの可視化 | **実装済み (v0.16.0 / v0.16.1)** |
| **フェーズ 21**（コンポジタ構造整理・不要コード削除・クランプ共通化） | `state.toplevels` の二重管理廃止と `wm.windows` への一本化、`ManagedWindow::clamp_content_loc` によるクランプ処理共通化と幾何学マージン明確化、未使用デッドコード削除、XKB Unicode キーマップ 64 スロット超マルチバッチロールオーバー検証 | 高 | Wayland ウィンドウ二重カウント・二重コールバック送出の根絶、保守性・可読性の向上、長文ペースト時の堅牢性保証 | **実装済み (v0.17.0)** |
| **フェーズ 22**（ゼロアロケーション・タイムライントレーシング ＆ Perfetto 連携） | 32B 固定長イベント・スレッド独立リングバッファ、Chrome Trace Event JSON / `.gz` 出力器、`frame_id` 跨スレッド非同期フロー・ドロップ原因追跡・`TIOCOUTQ` 監視、高頻度マウスインプレース共結成、WM 状態遷移カウンタトラック (`win_{id}_state`)、連番スナップショット、panic 時安全ダンプ、HUD 溢れ表示 (`Ovf`) | 最優先 | ナノ〜マイクロ秒精度でのパイプライン・ボトルネック追跡、フレームドロップ原因の完全可視化、ui.perfetto.dev によるタイムライン解析 | **実装済み (v0.18.0)** |
| **フェーズ 23**（Wayland ポインタフレーム分離 ＆ 水平スクロール対応） | `wl_pointer.motion` と `axis`/`button` の独立 `wl_pointer.frame` 分離（GTK3/WebKitGTK/Tauri 早期リターン問題解消）、SGR マウス水平スクロール（`WheelLeft`/`WheelRight`、`raw_btn & 67`）、`under_from_surface_tree` サブサーフェスヒットテスト（ADR-0004） | 最優先 | openidea 等の GTK3/Tauri アプリにおけるホイールスクロール完全動作、macOS (Ghostty) / Windows (cnotty) での滑らかな 2D トラックパッド追従 | **実装済み (v0.19.0)** |
| **フェーズ 24**（非同期パイプライン・SIMD JPEG・ベクタード I/O） | M1: `libc::writev` によるフレーム組み立て memcpy 全廃ゼロコピー化、M2: 純粋 Rust JPEG エンコーダの AVX2/NEON SIMD 化（3.29倍高速化・ビット完全一致 INV-4）、M3: ダブルバッファリング 2 段パイプライン（`termway-async-render` と `termway-async-write`、順序保証 INV-1・状態分離 INV-2・端末保護 INV-5）、安全弁（`TERMWAY_JPEG_SIMD=0`, `TERMWAY_PIPELINE=serial`）、ADR-0005・開発指示書完備 | 最優先 | 1080p JPEG エンコード所要時間 13.07ms→3.98ms（3.29x）、エンコード・送信の完全並列動作（実効フレーム周期 $\max(T_{enc}, T_{write})$ 達成） | **実装済み (v0.20.0)** |
| **フェーズ 25**（8方向ウィンドウリサイズ ＆ パーシャル画面外ドラッグ移動） | 外枠4辺・4隅の 8 方向リサイズ（Top, Bottom, Left, Right, TopLeft, TopRight, BottomLeft, BottomRight、24px コーナー / 6px エッジ判定、最小サイズガード `100x60`、反対端を静止させる `loc` & `size` 協調計算）、OSC 22 カーソル形状同期（`ew-resize`, `ns-resize`, `nwse-resize`, `nesw-resize`）、ウィンドウ画面外ドラッグ（パーシャル・オフスクリーン移動、大画面ウィンドウの端部・右下ハンドル到達性確保、タイトルバー迷子防止の 48px 最低マージンクランプ） | 高 | 小さな端末画面での大画面ウィンドウ（openidea, ブラウザ等）操作性・端部アクセス性の劇的向上、直感的なデスクトップ並みの 8 方向リサイズ体験 | **実装済み (v0.21.0)** |
| **フェーズ 26**（VS Code 端末互換性改善 ＆ CLI 整理） | VS Code 統合ターミナル等での Kitty クエリ偽陽性防止と Sixel 優先選択、旧 `--wayland` CLI オプション廃止 | 中 | VS Code 統合ターミナル等での初回描画の確実な Sixel 動作、CLI 仕様の簡素化 | **実装済み (v0.22.0)** |
| **フェーズ 27**（セキュリティ境界強化） | D-Bus Secret Service 中継の Allow-list・破壊的操作遮断、OSC 52 / Paste 1MiB 上限・`--no-osc52`、`--no-host-keyring` / `--no-polkit`、`XDG_RUNTIME_DIR` 検証、仮想解像度上限クランプ | 最優先 | 信頼境界の厳格化と権限・クリップボード・シム経由のリスク低減 | **実装済み (v0.23.0)** |
| **フェーズ 28**（OSS リポジトリ構造・ドキュメント標準化） | `CHANGELOG.md` / `CONTRIBUTING.md` / `SECURITY.md` / `AGENTS.md` / `.github/` テンプレート導入、`docs/` 小文字 `kebab-case` 統一、設計パック・レポート整理、`v0.24.0` 全 156 テスト検証同期 | 中 | プロジェクト間の保守性・オンボーディング性向上とドキュメント一貫性の確立 | **実装済み (v0.24.0)** |
| **フェーズ 28.5**（ネスト互換・複数部分オーバーレイ統合 ＆ 堅牢化） | Kitty 最大 8 個の互いに素な部分オーバーレイ（`i=2..9`, [ADR-0006](adr/0006-multiple-disjoint-partial-overlays.md)）・`q=2` 削除応答抑制、`--no-wm` モード、`Alt`/`Super` 修飾キー対応、OSC 52 遅延読み取り、Maximize `configure` 再送、親 `termway_wrap_*` 回避＆`PATH` 復元、TTY 切断時スピン修正、WM 操作時の全画面クリア削減、追加ユニットテスト（全 166 テスト + 1 ignored） | 最優先 | 疎更新時の大幅な帯域・リベース削減、Kitty/Zellij 上でのネスト `sway` 実用動作と各種実運用バグ解消 | **実装済み (v0.25.0)** |

---

## 16. 開発計画と完了状況（v0.26.0〜v0.29.1 完了）

`v0.29.1` 時点でフェーズ 1〜39（および WezTerm 向け Kitty 配置 ID 自動省略修正 `v0.29.1` / PR #1）はすべて完了済みです。以下は開発ロードマップの**ギャップに基づく計画**であり、完了したフェーズには実装済みバージョンを追記しています。

### 16.1 ギャップ監査（基準: v0.25.0 実測 / G-1〜G-9 は v0.26.0〜v0.29.0 で全項目解消済み）

| # | ギャップ | 根拠（コード位置） | 影響 |
| :--- | :--- | :--- | :--- |
| G-1 | Wayland プロトコル不足: CPU 合成互換プロトコル（`xdg_output_v1` / `wp_presentation` / `wp_cursor_shape_v1` / `xdg_activation_v1` / `zwp_pointer_constraints_v1` / `zwp_relative_pointer_v1`）および GPU レンダラ前提プロトコル（`zwp_linux_dmabuf_v1`）が未登録 | [`src/compositor/state.rs`](../src/compositor/state.rs) の global 登録は compositor / xdg-shell / decoration / shm / xwayland-shell / fractional-scale / viewporter / seat / output / data-device / primary-selection / text-input のみ | クライアント要求カーソル形状の OSC 22 未反映、vsync 同期不可、一部クライアントの互換性不足（なお `dmabuf` は [`src/compositor/renderer.rs`](../src/compositor/renderer.rs) が純粋 CPU `PixmanRenderer` のため EGL/GBM 導入と対） |
| G-2 | `ShmState::new::<Self>(dh, vec![])` で `Abgr8888` / `Xbgr8888` フォーマットを広告していない | [`src/compositor/state.rs`](../src/compositor/state.rs)（Smithay 既定により必須 `Argb8888` / `Xrgb8888` のみ広告） | `TermwayRenderer` のネイティブ形式（`Fourcc::Abgr8888`）と一致せず、ピクセル配列の不要な色変換が発生 |
| G-3 | 外部入力境界の継続的堅牢性検証（ファジング）・安全な `libc` → `nix` 整理・信頼境界 ADR の未完 | [`src/protocol/`](../src/protocol/)・[`src/session/`](../src/session/)・[`src/terminal/`](../src/terminal/)（解像度上限 8K ＆ Paste 1MiB 上限と OSC 52 / Secret Bridge 制御は `v0.23.0` で実装済み） | SGR/キーボード/端末クエリ/D-Bus 解析に対する異常入力検証不足、`unsafe`/`libc` 呼び出し残存、設計意図の ADR 未固定 |
| G-4 | CI 品質ゲートの不足と **`test-aarch64`（QEMU NEON）の重大な網羅漏れ** | [`.github/workflows/ci.yml`](../.github/workflows/ci.yml)（`build` + `test` のみ。さらに `test-aarch64` で `unit_jpeg_simd` / `unit_pipeline` / `unit_trace` / `unit_vectored` / `unit_secret_bridge` を未実行） | ARM NEON 版 JPEG の INV-4 ビット完全一致が CI で未検証。clippy / fmt / 依存監査 / フォールバックビルド / 帯域リグレッションも自動検知不能 |
| G-5 | CI に廃止済み依存（`xvfb` / `openbox`）が残存 | [`.github/workflows/ci.yml`](../.github/workflows/ci.yml)（`v0.6.0` でレガシー X11 エンジン廃止済み） | セットアップ時間の浪費と誤解を招く依存宣言 |
| G-6 | JPEG が 4:2:0 サブサンプリング固定、Sixel が RGB332 固定減色（ただし 6px 帯キャッシュ依存あり） | [`src/protocol/jpeg.rs`](../src/protocol/jpeg.rs)（SOF0 4:2:0 固定）、[`src/protocol/sixel.rs`](../src/protocol/sixel.rs)（`SixelStreamEncoder` のダーティバンドキャッシュが固定 RGB332 パレットを前提） | 高コントラストなテキスト・UI 境界の色にじみ残存（JPEG）、静止写真での階調不足（Sixel） |
| G-7 | 設定ファイル機構が存在しない（CLI・`TERMWAY_*` 環境変数が多数並存） | `--config` / `~/.config/termway/` への参照が皆無 | 起動オプションの管理・共有・再現性が困難 |
| G-8 | 仮想画面自体のパン／スクロールがない | 画面外ウィンドウドラッグ（`v0.21.0`）は実装済み、仮想デスクトップのビューポート移動は未実装 | 小さな端末画面で大きな仮想解像度（`--width`/`--height`）を使う運用が困難 |
| G-9 | ローカル実行時（非 SSH）の Kitty 共有メモリ転送（`t=s`）最適化が未実装 | [`src/protocol/kitty.rs`](../src/protocol/kitty.rs)（現在は常に Base64 + zlib-ng で PTY 経由転送） | 同一ホスト端末でも Base64 符号化と PTY 書込帯域のコストを毎回支払っている |

### 16.2 フェーズ計画

#### v0.26.0 — 品質ゲート・入力堅牢性・即効性 Wayland 互換性

CI の盲点（特に `aarch64` SIMD の INV-4 未検証）を塞ぎ、CPU 合成 (`PixmanRenderer`) のまま低リスクに効く Wayland プロトコルを一気に取り込みます。

| フェーズ | 項目 | 優先度 | 期待効果 | ステータス |
| :--- | :--- | :---: | :--- | :--- |
| **フェーズ 29**（CI 品質ゲート ＆ `aarch64` SIMD テスト網羅） | `clippy -D warnings`（既存警告の解消を含む） / `cargo fmt --check` / `cargo-deny` / `cargo-audit` / `--no-default-features`（`miniz_oxide` フォールバック）ビルドを追加。`test-aarch64` に `unit_jpeg_simd` / `unit_pipeline` / `unit_trace` / `unit_vectored` / `unit_secret_bridge` を追加。さらに `perf_pipeline` の決定的ゲート（INV-4 ビット完全一致・出力バイト数上限。wall-clock 時間は共有ランナーの揺らぎ対策として非ブロッキング計測のみ）と廃止済み `xvfb` / `openbox` 削除を実施（G-4, G-5） | 最優先 | x86_64/aarch64 双方での INV-4 保証とリグレッション自動検知（偽陽性フレーク回避） | **実装済み (v0.26.0)** |
| **フェーズ 30**（外部入力パーサのファジング ＆ 安全な `nix` 移行 ＆ ADR-0007） | `cargo-fuzz` による外部入力パーサ（SGR マウス・キーボード stdin・端末クエリ応答・D-Bus メッセージ解析）のファジング整備。単純な `libc` 呼び出し（`getuid` / `access` / `kill` / `isatty` / `fcntl`）の安全な `nix` 移行（※ `writev`・`ioctl`・`PR_SET_PDEATHSIG`・`RawModeGuard` 等の非同期シグナル安全／ゼロアロケーション経路は INV-5・性能要件保護のため対象外）。`v0.23.0` で確定した OSC 52 / Secret Bridge 既定値と境界設計を **ADR-0007** として成文化（G-3） | 最優先 | 異常入力に対する crash 耐性向上、`unsafe` 表面積の安全な縮小、信頼境界仕様の明文化 | **実装済み (v0.26.0)** |
| **フェーズ 31**（軽量 Wayland 相互運用性パック：`wp_cursor_shape_v1` / `xdg_output_v1` / `xdg_activation_v1` / SHM `ABGR8888`） | `PixmanRenderer` と親和性の高い軽量グローバルを先行実装：`wp_cursor_shape_v1`（クライアント要求カーソル形状の OSC 22 反映）、`xdg_output_v1`（論理出力ジオメトリ整合）、`xdg_activation_v1`（アクティベーション応答・タスクバー urgency 表示）、`ShmState` への `Abgr8888` / `Xbgr8888` 追加広告（G-1, G-2） | 最優先 | 大掛かりな GPU レンダラ改造なしにアプリケーション互換性・カーソル体験・色変換削減を即座に獲得 | **実装済み (v0.26.0)** |

#### v0.27.0 — 描画同期・適応型パイプライン・ローカル高速化

`wp_presentation` による描画クロック同期と、既存 `TIOCOUTQ` 計測を活用した適応制御、およびローカル環境での高速転送パスを整備します。

| フェーズ | 項目 | 優先度 | 期待効果 | ステータス |
| :--- | :--- | :---: | :--- | :--- |
| **フェーズ 32**（`wp_presentation` ＆ `--adaptive` 適応制御ループ） | `wp_presentation`（`clock_id` / プレゼン完了フィードバック）を実装し、`--fps` ペーシングとクライアント描画を同期。併せて既存 `TIOCOUTQ` 滞留・`write_idle` / `encode_stall`・`--profile` p99 を入力に、fps・JPEG quality・部分矩形閾値を制御する `--adaptive` / `TERMWAY_ADAPTIVE=1`（`--profile` JSON へ制御履歴出力）を実装 | 最優先 | クライアント描画のティアリング・空振り削減、SSH・混雑回線での自動フレームドロップ抑制 | **実装済み (v0.27.0)** |
| **フェーズ 33**（ローカル Kitty 共有メモリ転送 `t=s` ＆ 無圧縮 `f=32` 検証） | §17「今後の展望」の具体化。非 SSH のローカル端末接続時に **Kitty POSIX 共有メモリ転送（`t=s`）**によるゼロ PTY 帯域・Base64 不要の高速転送パスを実装し、非対応時のフォールバックと無圧縮 `f=32`（`--no-compress`）とのベンチマーク比較を整備（※ `f=100` は PNG 形式のため対象外）（G-9） | 高 | ローカル環境におけるエンコード CPU 負荷・Base64 膨張・PTY 書込遅延の大幅削減 | **実装済み (v0.27.0)** |
| **フェーズ 34**（JPEG サブサンプリング選択 ＆ Sixel パレット最適化） | `--jpeg-subsampling 4:4:4\|4:2:2\|4:2:0\|auto`（UI 画面での自動切替含む、スカラー・AVX2・NEON で INV-4 ビット完全一致を維持）。Sixel は `SixelStreamEncoder` の 6px ダーティバンドキャッシュ（固定 RGB332 前提）を破壊しないよう、ヒステリシス付き低頻度更新（初回・全画面・15 フレーム以上経過かつ 50% 以上変更時）に限定して RGB555 ヒストグラム＋Median-Cut 256 色パレット最適化（`--sixel-palette adaptive`）を導入（G-6） | 高 | テキスト・UI 境界の色にじみ低減、静止画・動画の部分更新性能を損なわない階調品質向上 | **実装済み (v0.27.0)** |

#### v0.28.0 — 設定管理・仮想画面パン・入力拡張

| フェーズ | 項目 | 優先度 | 期待効果 | ステータス |
| :--- | :--- | :---: | :--- | :--- |
| **フェーズ 35**（設定ファイル `~/.config/termway/config.toml` ＆ ADR-0008） | `--config <PATH>` と既定パス読込、優先順位 **CLI > 環境変数 > ファイル** を **ADR-0008** として採択。`--query` に有効設定・参照元ダンプを追加（G-7） | 高 | 起動オプションの再現性・共有性向上、CLI / 環境変数の肥大化抑制 | **実装済み (v0.28.0)** |
| **フェーズ 36**（仮想画面パン `--virtual-size`） | `--virtual-size <WxH>` で端末画面より大きな仮想デスクトップを定義し、タスクバーインジケータやマウス操作等（ホストショートカットと衝突しない操作系）でビューポート移動・論理／物理座標整合を実装（G-8） | 高 | 小さな端末画面で大画面アプリ・複数ウィンドウ群を実用的に運用可能化 | **実装済み (v0.28.0)** |
| **フェーズ 37**（`zwp_text_input_v3` preedit HUD ＆ ポインタキャプチャ系） | `zwp_text_input_v3` の preedit-string・commit・cursor-rect を端末側 HUD／オーバーレイへ描画。併せてゲーム・CAD 向けの `zwp_pointer_constraints_v1` / `zwp_relative_pointer_v1` を実装（G-1） | 中 | 日本語等の IME 変換過程の可視化、相対マウス・ポインタロック系アプリの互換性獲得 | **実装済み (v0.28.0)** |

#### v0.29.0 — 配布基盤・実験的 GPU バックエンド

| フェーズ | 項目 | 優先度 | 期待効果 | ステータス |
| :--- | :--- | :---: | :--- | :--- |
| **フェーズ 38**（musl スタティック ＆ ディストロ配布 ＆ 端末互換マトリクス） | `x86_64-unknown-linux-musl` ビルド追加、deb / rpm / AUR パッケージ、`docs/guides/terminal-matrix.md`（Kitty / Ghostty / WezTerm / Foot / Windows Terminal / VS Code / iTerm2 × プロトコル機能対応表）の整備 | 中 | glibc 非互換環境での導入障壁除去、端末別機能差異の一次情報整備 | **実装済み (v0.29.0)** |
| **フェーズ 39**（実験的 GPU/dmabuf レンダラ：`zwp_linux_dmabuf_v1` ＋ オプショナル EGL/GBM） | 既定の軽量ヘッドレス `PixmanRenderer`（GPU 不要の SSH 先サーバ互換）を維持した上で、オプトイン `--gpu` バックエンドとして実行時 `dlopen` による EGL/GBM 初期化＋GPU-to-CPU リードバック（非対応時は線形 dmabuf CPU フォールバック）付き `zwp_linux_dmabuf_v1` を実装（G-1） | 中 | GPU 搭載ローカル／仮想環境での Wayland GPU クライアント動作とコンパイル時 GPU 依存・既定バイナリ軽量性への悪影響ゼロの両立 | **実装済み (v0.29.0)** |

### 16.3 実施順序と依存関係

```mermaid
flowchart LR
    P29["P29: CI 品質ゲート / aarch64 SIMD"] --> P30["P30: ファジング / nix / ADR-0007"]
    P29 --> P31["P31: 軽量 Wayland パック"]
    P29 --> P32["P32: wp_presentation / --adaptive"]
    P29 --> P35["P35: config.toml / ADR-0008"]
    P31 --> P32
    P31 --> P36["P36: 仮想画面パン"]
    P29 --> P37["P37: IME HUD / ポインタ制約"]
    P31 --> P39["P39: 実験的 EGL/GBM + dmabuf"]
    P32 --> P33["P33: Kitty t=s SHM / f=32 検証"]
    P32 --> P34["P34: JPEG subsampling / Sixel"]
    P35 --> P38["P38: musl / distro pkg / 対応表"]
```

> [!IMPORTANT]
> **P29（CI 品質ゲート ＆ `aarch64` SIMD 網羅）を他の全フェーズに先行**させてください。以降の全作業は clippy / fmt / 依存監査 / フォールバックビルド / `x86_64`・`aarch64` 双方の決定論的ゲートを通過させる必要があります。
> **P39（実験的 EGL/GBM ＋ `zwp_linux_dmabuf_v1`）で得た GPU バッファ取り扱いの知見**は §17 の DRM/KMS バックエンド判断の前提となるため、DRM 検討は P39 完了後に再評価します。

### 16.4 採択済み ADR（フェーズ 30・35）

| ADR 番号 | タイトル | 決定事項 | 対象フェーズ |
| :--- | :--- | :--- | :--- |
| [ADR-0007](adr/0007-trust-boundary-defaults.md) | クリップボード・シークレット中継の信頼境界既定値と制限方針 | `v0.23.0` で導入した OSC 52 / Secret Service ブリッジの既定有効＋opt-out（`--no-osc52` / `--no-host-keyring` / `--no-polkit`）方針と各上限値の成文化 | フェーズ 30 |
| [ADR-0008](adr/0008-config-file-precedence.md) | 設定読込の優先順位階層（CLI > 環境変数 > `config.toml`） | 設定ファイル形式・パス・検証規則・`--query` 設定ダンプ・`TERMWAY_*` 環境変数採否指針 | フェーズ 35 |

### 16.5 意図的に後回しとする項目

| テーマ | 判断 | 理由 |
| :--- | :--- | :--- |
| **ビルトイン WM キーボードショートカット**（`Alt+Tab` 等） | 非対応（意図的見送り） | ホスト OS / 端末側ショートカットと衝突して届かず、またネスト WM（`sway` 等）やアプリ側への `Alt`/`Super` 透過操作を奪うため。ウィンドウ切替はタスクバー UI、キーボード駆動は `--no-wm` + 外部 WM で対応する |
| **DRM / KMS バックエンド**（§17） | 引き続き将来検討（独立バックエンド） | P39 で `dlopen` ベースのオプトイン EGL/GBM＋dmabuf リードバックを確立し、`PixmanRenderer` との共存知見を獲得。一方 DRM/KMS 直接出力は DRM マスタ取得・VT 切替・GPU 合成全面移行を伴い「TTY/SSH 内の端末画像表示」とは別系統の起動パスとなるため、必要に応じて独立モードとして再検討する |
| **Zstandard / LZ4 / QOI 圧縮**（§17） | 標準化観測のみ（`docs/adr/` に調査記録） | Kitty Graphics Protocol が RFC 1950 zlib 以外を定義しておらず、対応端末が独自拡張フォークに限定されるため、実装しても後方互換フォールバックが必須で効果が出ない |

---

## 17. 次期ロードマップ（v0.30.0〜 計画：堅牢化・I/O 安全性・実運用最適化）

`v0.29.1` 時点のソースコード監査およびコンテナ／VPS／SSH 越しの実運用知見から特定されたギャップに基づき、`v0.30.0` 以降のロードマップ（**フェーズ 40〜43**）を策定します。

### 17.1 監査精査・実運用ギャップ一覧（基準: `v0.29.1` 実コード検証）

| ID | 根拠 | 該当コード | 検証された事象・影響 |
| :--- | :--- | :--- | :--- |
| **G-10** | 静的監査 | [`src/backend/vectored.rs`](../src/backend/vectored.rs), [`src/backend/terminal.rs`](../src/backend/terminal.rs) | `writev_all` が `EAGAIN` + `poll` タイムアウト時に無制限リトライするため、PTY 閉塞や端末ハング時に `Drop::join()` が終了できなくなる（`INV-5` 脅威）。また `TerminalBackend` が `writev_all` の `Err` を無視し、非 `STDOUT` fd でも `stdout.lock()` を取得している |
| **G-11** | 静的監査 | [`src/session/secret_bridge.rs`](../src/session/secret_bridge.rs) | `Connection::call` がタイムアウト無しで応答待ちループするため、ホスト D-Bus 無応答時に起動がハングし得る |
| **G-12** | 静的監査 | [`src/protocol/keyboard.rs`](../src/protocol/keyboard.rs), [`src/compositor/mod.rs`](../src/compositor/mod.rs) | 不正 UTF-8 先頭バイトで `KeyboardParser::parse` が `None` を返し、`input_buffer <= 32B` のとき後続キー入力が実質停止する。また `>` 始まり等の不完全 CSI も 16B 未満で待機する |
| **G-13** | 静的監査 | [`src/compositor/mod.rs`](../src/compositor/mod.rs) | `process_terminal_input` が `\x1b[6;` / `\x1b[4;` をバッファ任意位置から `find` で検索して `drain(start..end)` するため、入力混入・誤マッチ時に `apply_terminal_size` が解像度を破壊する恐れがある |
| **G-14** | 監査 / 実運用 | [`src/terminal/query.rs`](../src/terminal/query.rs) | 各クエリ関数が個別に生 `tcsetattr`/`cfmakeraw`（panic 時未復元リスク）を行っており、また `query_graphics_protocol_via_da` が `XTVERSION` 未参照のため SSH 越し WezTerm 等では既定 Sixel へフォールバックする |
| **G-15** | 実運用 | [`src/session/mod.rs`](../src/session/mod.rs) | `/tmp/.X11-unix` 未作成の素の Docker/Ubuntu コンテナで `XWayland::spawn` が `ENOENT` で失敗する（`/tmp` が書込可でもディレクトリ自動生成をしないため） |
| **G-16** | 静的監査 | [`src/session/mod.rs`](../src/session/mod.rs) | `is_snap_command` が `PATH` 上の全同名ファイルを `read_to_string` で丸ごと読み込むため、巨大な ELF バイナリ等に対して無駄な I/O・メモリ消費が発生する |
| **G-17** | 静的監査 | [`src/trace/writer.rs`](../src/trace/writer.rs) | `--no-default-features`（`zlib-ng` 無効）ビルド時に `.gz` 指定へ無圧縮 JSON をそのまま書き出してしまう |
| **G-18** | 静的監査 | [`src/config.rs`](../src/config.rs) | `TERMWAY_KITTY_PLACEMENT_ID` が `config.toml`（`[protocol] kitty_placement_id`）および `--query` に未統合（なお `scale` の `TERMWAY_SCALE` 省略は [ADR-0008 §2.4](adr/0008-config-file-precedence.md) に基づく意図的仕様） |
| **G-19** | 静的監査 | [`src/display/damage.rs`](../src/display/damage.rs), [`src/compositor/state.rs`](../src/compositor/state.rs) | 境界外タイル `current_hash = 0` フォールバックの仕様コメント不足、および `surface_for_x11` における複数 X11 ウィンドウ時のヒューリスティック改善余地 |

### 17.2 フェーズ計画（フェーズ 40〜43）

#### v0.30.0 — 信頼性・I/O 堅牢化・入力パーサ厳格化（完了）

プロセス無応答ハングの根絶、入力パーサ・端末応答デコードの安全性確立、および SSH/プローブ統合を行います。

| フェーズ | 項目 | 優先度 | 期待効果 | ステータス |
| :--- | :--- | :---: | :--- | :--- |
| **フェーズ 40**（PTY 出力・シャットダウン堅牢化 ＆ D-Bus タイムアウト） | `writev_all` に `EAGAIN` 待機上限（時間/回数ベース）および終了要求フラグ連動キャンセルを導入し、`TerminalBackend::drop` での永久ハングを解消（`INV-5` 強化）。併せて書込エラー時のログ・ドロップ計上と非 `STDOUT` fd 時の不要 `stdout.lock()` 整理、`secret_bridge::Connection::call` への `SO_RCVTIMEO` タイムアウト付与を実施（G-10, G-11） | 最優先 | PTY 閉塞・tmux detach・D-Bus ハング時でも確実にシグナル終了・端末復元可能に | **実装済み (v0.30.0)** |
| **フェーズ 41**（端末入力／応答パーサ厳格化 ＆ プローブ統合） | `KeyboardParser` で不正 UTF-8 先頭バイト（および非 UTF-8 ゴミバイト）を 1 バイト消費するリカバリを追加。`process_terminal_input` の `\x1b[6;...t` / `\x1b[4;...t` 応答パーサを厳格化（数値パラメータ検証・起動時クエリ応答ウィンドウ限定・正当範囲外値の拒否）（G-12, G-13）。さらに [`src/terminal/query.rs`](../src/terminal/query.rs) のプローブ用 Raw モード復元を RAII ガード化し、`XTVERSION` (`CSI > 0 q`) を用いたプローブ統合により SSH 越し WezTerm/Kitty/Ghostty の Kitty 自動信頼に対応（G-14） | 最優先 | 不正バイトによるキー入力スタックと解像度誤破壊を根絶し、SSH 越し Kitty 自動判定精度を向上 | **実装済み (v0.30.0)** |

#### v0.31.0 — 透過ウィンドウ・コンテナ/VPS 実運用・設定一貫性・周辺堅牢化（完了）

Docker/Container Manager や VPS での実運用摩擦を解消し、設定解決規約・フォールバック出力の一貫性を完成させます。

| フェーズ | 項目 | 優先度 | 期待効果 | ステータス |
| :--- | :--- | :---: | :--- | :--- |
| **フェーズ 42**（コンテナ XWayland 自動整備・Snap 判定最適化・`.gz` 正規化・設定統一） | `check_x11_unix_writability` にて `/tmp/.X11-unix` 不在かつ `/tmp` 書込可なら `0o1777` で自動作成（`ensure_x11_unix_dir_at`）（G-15）。`is_snap_command` を ELF マジック除外＋先頭 4KB 読込へ最適化（G-16）。`trace/writer.rs` の `--no-default-features` 時も `miniz_oxide` の正規 GZIP フレーミング（RFC 1952 ヘッダ＋CRC32＋ISIZE）で `.gz` を生成（G-17）。`config.rs` に `kitty_placement_id`（`TERMWAY_KITTY_PLACEMENT_ID > config.toml > auto`）を追加し `--query` と統合（[ADR-0008 §2.4](adr/0008-config-file-precedence.md) に従い `TERMWAY_SCALE` は設けない）、さらに境界外タイルハッシュ仕様コメント明確化・`surface_for_x11` 多ウィンドウ整合チェックを実施（G-18, G-19） | 高 | Synology Docker 等素のコンテナでの XWayland 即時起動、起動時巨大バイナリ読込回避、`--no-default-features` での `.gz` 破損根絶、設定解決規約との完全整合 | **実装済み (v0.31.0)** |

#### v0.32.0 以降 — GPU 実用成熟化 ＆ 継続的品質検証

| フェーズ | 項目 | 優先度 | 期待効果 | ステータス |
| :--- | :--- | :---: | :--- | :--- |
| **フェーズ 43**（`--gpu` 実機ベンチマーク ＆ 継続的ファジング拡張） | 実 GPU（Intel/AMD/NVIDIA + `/dev/dri/renderD128`）環境で Wayland 3D/dmabuf クライアントを用いた `--gpu` リードバック動作検証・性能計測レポートを `docs/reports/` へ整備。併せて `fuzz/` に `process_terminal_input`（端末応答 + キーボード + Paste 混在ストリーム）ターゲットを追加し CI 連動（スモーク実行） | 中 | GPU 搭載環境向け `--gpu` モードの実機保証と入力境界リグレッションの自動抑止 | 計画済み |

### 17.3 実施順序と依存関係

```mermaid
flowchart LR
    P40["P40: writev/D-Bus タイムアウト (G-10, G-11)"] --> P41["P41: 入力/応答パーサ厳格化 & プローブ統合 (G-12..G-14)"]
    P40 --> P42["P42: コンテナX11 / Snap / .gz / 設定統一 (G-15..G-19)"]
    P41 --> P43["P43: GPU 実機検証 & ファジング拡張"]
    P42 --> P43
```

---

## 18. 今後の展望 (Future Horizons)

| テーマ | 概要 | 期待される価値 |
| :--- | :--- | :--- |
| **Direct Scanout / DRM バックエンド探索** | ヘッドレス/仮想端末に加え、DRM/KMS 直接描画バックエンドの実験的検討（[16.5](#165-意図的に後回しとする項目) の方針により独立モードとして将来検討） | 端末を介さないベアメタル/コンソール環境での直接GUI動作 |
| **Wayland 経由リモートクリップボード／マルチモニター** | 複数 `wl_output` 仮想出力や仮想モニター分割の検討（`--virtual-size` 単一仮想デスクトップからの発展） | 広画面マルチディスプレイ端末環境でのさらなる作業効率化 |
| **次世代圧縮アルゴリズム（Zstandard / LZ4 等）の検証** | Kitty 規格外（RFC 1950 zlib 以外）の超高速圧縮方式（Zstandard / LZ4 / QOI 等）のフィージビリティ調査。端末エミュレータ側の標準規格拡張やカスタム拡張ハンドシェイクの可能性を検証（[16.5](#165-意図的に後回しとする項目) の方針により標準化観測のみ） | zlib を超える極小圧縮遅延（GB/s 級）の実現可能性の模索 |


