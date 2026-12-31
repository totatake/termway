# テスト方針・仕様およびトレーサビリティ (`termway`)

本ドキュメントは `termway` のテスト方針、実行方法、テストスイート仕様一覧、および [requirements.md](requirements.md) との要件・テストトレーサビリティを定義します。直近のテスト実行ログは [reports/test-results.md](reports/test-results.md) を参照してください。

---

## 1. テスト実行手順

```bash
# 全テストスイート実行（単体・結合・ベンチマーク・E2E）
cargo test

# リリース最適化有効での全テスト・ベンチマーク実行
cargo test --release

# 特定スイートの実行例（例: aarch64 QEMU / CI 向けユニットサブセット）
cargo test --test unit_damage_tracker --test unit_compositor --test unit_sixel_encoder \
  --test unit_keyboard --test unit_terminal --test unit_sgr_mouse
```

---

## 2. 要件・テスト トレーサビリティマトリクス

```mermaid
flowchart LR
    subgraph Requirements["要件定義 (Requirements)"]
        FR1["FR-1: 端末画面描画 (Kitty Graphics / zlib)"]
        FR2["FR-2: 差分更新 (Tile Damage Tracking)"]
        FR3["FR-3: マウス入力・ホバー (SGR 1006 / 1003h)"]
        FR4["FR-4: キー入力・修飾キー (Keyboard / Poll)"]
        FR5["FR-5: 端末保護・安全復元 (RAII Guard)"]
        FR7["FR-7: 端末プロトコル自動検証 (Capability Check)"]
        FR10["FR-10: 双方向クリップボード同期 (OSC 52 / Paste)"]
        FR12["FR-12: Sixelプロトコル対応 & ピクセルパーフェクト追従"]
        FR16["FR16: Smithay Wayland コンポジタ & XWayland 統合"]
        FR18["FR-18: ハイブリッド D-Bus セッション & Secret Service 中継"]
        FR19["FR-19: Polkit 認証エージェント連携 (特権GUI昇格)"]
        FR21["FR-21: コマンド存在性・PATH 事前検証 (Exit 127)"]
        FR22["FR-22: /tmp/.X11-unix 書込権限事前検査"]
        FR23["FR-23: Wayland データデバイスフォーカス & シリアル整合性"]
        FR24["FR-24: XDG Popup & X11 Override-Redirect メニュー制御"]
        FR25["FR-25: ウィンドウ最小化・最大化・タスクバー管理 (WindowManager)"]
        FR26["FR-26: 動的ターミナルリサイズ追従 (SIGWINCH)"]
        FR27["FR-27: リアルタイムパフォーマンス HUD (--hud)"]
        FR28["FR-28: 起動時スプラッシュスクリーン (--no-splash)"]
        FR29["FR-29: パフォーマンスプロファイリング (--profile)"]
        FR30["FR-30: Sixelバンドキャッシュ & Kittyストリーミング"]
        FR31["FR-31: 統一FDポーリング & fpsフレームペーシング"]
        FR34["FR-34: Wayland Fractional Scale & HiDPI 制御"]
        FR35["FR-35: OSC 22 マウスカーソル形状同期"]
        FR36["FR-36: Kitty Keyboard Protocol (CSI u)"]
        FR37["FR-37: Wayland Primary Selection & 中クリックペースト"]
        FR38["FR-38: OSC 2 端末タブタイトル動的同期"]
        FR39["FR-39: Kitty Graphics JPEG 拡張 (f=101) & 30fps 即時フレームフラッシュ"]
        FR40["FR-40: SGR-Pixels 高精度 1px マウストラッキング (DECSET 1016h)"]
        FR43["FR-43: ゼロアロケーション・タイムライントレーシング (--trace)"]
        FR44["FR-44: Wayland ポインタフレーム分離 & 水平スクロール (GTK/Tauri 互換)"]
        FR45["FR-45: 透過ウィンドウ背景 (--transparent)"]
        FR46["FR-46: 透過モードのセル境界整列タイル差分転送 (--transparent)"]
        FR47["FR-47: 仮想デスクトップのマウス座標と予約行の一致 (--virtual-size)"]
        FR48["FR-48: フォント変更後のセルサイズ再取得 (SIGWINCH)"]
        FR49["FR-49: マウス操作の空再描画の抑止とサーフェス破棄時の再描画"]
        FR50["FR-50: 透過モードの非乗算アルファ変換の SIMD 高速化 (--transparent)"]
        FR51["FR-51: 変化した領域だけの再描画（部分再描画）"]
        FR52["FR-52: ロックキー有効時の修飾キーとテンキーの解析"]
    end

    subgraph Verification["テスト検証 (Verification)"]
        T_Sys["system_e2e_gui<br/>(システムE2Eテスト: 2件)"]
        T_Integ["integration_pipeline<br/>(結合テスト: 13件)"]
        T_Mouse["unit_sgr_mouse<br/>(単体テスト: 7件)"]
        T_Kitty["unit_kitty_encoder<br/>(単体テスト: 28件)"]
        T_KittyOverlays["unit_kitty_partial_overlays<br/>(単体テスト: 27件)"]
        T_Term["unit_terminal<br/>(単体テスト: 19件)"]
        T_Damage["unit_damage_tracker<br/>(単体テスト: 12件)"]
        T_Key["unit_keyboard<br/>(単体テスト: 14件)"]
        T_Comp["unit_compositor<br/>(単体テスト: 72件)"]
        T_Sess["unit_session<br/>(単体テスト: 10件)"]
        T_Secret["unit_secret_bridge<br/>(単体テスト: 10件)"]
        T_Sixel["unit_sixel_encoder<br/>(単体テスト: 9件)"]
        T_Trace["unit_trace<br/>(単体テスト: 10件)"]
        T_Vectored["unit_vectored<br/>(単体テスト: 6件)"]
        T_JpegSimd["unit_jpeg_simd<br/>(単体テスト: 9件)"]
        T_Pipeline["unit_pipeline<br/>(単体テスト: 10件)"]
        T_Perf["perf_pipeline<br/>(性能ベンチマーク: 3件)"]
        T_Config["unit_config<br/>(単体テスト: 8件)"]
    end

    FR1 --> T_Kitty
    FR1 --> T_Sys
    FR2 --> T_Damage
    FR2 --> T_Sys
    FR3 --> T_Mouse
    FR3 --> T_Integ
    FR3 --> T_Comp
    FR4 --> T_Key
    FR5 --> T_Term
    FR7 --> T_Integ
    FR10 --> T_Comp
    FR12 --> T_Sixel
    FR16 --> T_Comp
    FR16 --> T_Sys
    FR18 --> T_Sess
    FR18 --> T_Secret
    FR19 --> T_Sess
    FR21 --> T_Sess
    FR22 --> T_Sess
    FR23 --> T_Comp
    FR24 --> T_Comp
    FR25 --> T_Comp
    FR26 --> T_Comp
    FR27 --> T_Comp
    FR28 --> T_Comp
    FR29 --> T_Perf
    FR29 --> T_Comp
    FR30 --> T_Sixel
    FR30 --> T_Kitty
    FR31 --> T_Comp
    FR31 --> T_Integ
    FR34 --> T_Comp
    FR35 --> T_Comp
    FR36 --> T_Key
    FR37 --> T_Comp
    FR38 --> T_Comp
    FR39 --> T_Kitty
    FR39 --> T_Integ
    FR39 --> T_Comp
    FR40 --> T_Mouse
    FR40 --> T_Comp
    FR40 --> T_Integ
    FR44 --> T_Mouse
    FR44 --> T_Comp
    FR45 --> T_Comp
    FR45 --> T_Config
    FR45 --> T_Pipeline
    FR45 --> T_Integ
    FR46 --> T_KittyOverlays
    FR46 --> T_Pipeline
    FR47 --> T_Comp
    FR48 --> T_Term
    FR48 --> T_Comp
    FR48 --> T_Pipeline
    FR49 --> T_Comp
    FR50 --> T_Comp
    FR51 --> T_Comp
    FR51 --> T_Damage
    FR52 --> T_Key
```

---

## 3. テストスイート一覧 (Test Specifications)

| テストターゲット | テスト数 | 検証内容 |
| :--- | :---: | :--- |
| `src/lib.rs` | 8 | 純粋 Rust Baseline JPEG (YCbCr 4:2:0) エンコーダ（SOF0, DQT, DHT, SOS）、任意ストライド部分矩形抽出、奇数解像度、1x1〜1080p 色再現性・高解像度ベンチマーク、固定小数点逆数乗算テーブル、端末テキストサニタイズ、CJK 文字カラム幅計算 |
| `tests/unit_compositor.rs` | 72 | `TermwayState` / `WindowManager` ドメイン操作、SSD/CSD 装飾、最大化・80%中央復元・最小化、8方向リサイズ（4辺・4隅）・安全画面外ドラッグ移動、動的リサイズ (`SIGWINCH`)、OSC 52 クリップボード送信と選択解除時クリア、`--no-wm` ホバー・最小化ガード、ネスト Xwayland ラッパー除外 (`find_xwayland_in_path`)、Xauthority エンコード・`0o600` 作成・symlink 拒否、`ensure_secure_runtime_dir_in` の symlink/緩権限拒否、`open_private_write` の `0o600`/symlink 拒否、WM 操作時の不要な全画面クリア回避、マウスホイール（上下・左右ディスパッチ、Wayland ポインタフレーム分離、冗長 `pointer.motion` 抑止）、`--virtual-size` 仮想デスクトップパン＆座標変換・タスクバーパン操作・エッジインジケータ、`zwp_text_input_v3` IME Preedit HUD＆タスクバー表示、`zwp_pointer_constraints_v1` / `zwp_relative_pointer_v1` 相対モーション＆コンファイン境界クランプ、スプラッシュ描画・消去、JSON 状態ダンプ、UTF-8 日本語入力、Fractional Scale / Viewporter / HiDPI スケールレンダリング、OSC 22 カーソル形状同期 (`wp_cursor_shape_v1`)、`xdg_output_v1`、`xdg_activation_v1`（タスクバー urgency 表示と raise 時解除）、`wp_presentation` プレゼンテーション同期＆`--adaptive` 適応制御ループ、SHM `ABGR8888` / `XBGR8888` 広告、Wayland Primary Selection、OSC 2 端末タブタイトル同期、SGR-Pixels (1016h) 1px 精度マウスディスパッチ、`TERMWAY_NO_CURSOR_SHAPE` オプトアウト、`TERMWAY_FPS`、`LatencyHistogram` p95/p99 レイテンシ検証、`--transparent` 透過モードのアルファ 0 背景クリア＆SSD 装飾の不透明維持・乗算済み → 非乗算 RGBA インプレース変換（全組合せの丸め一致・往復量子化誤差）・サーフェスなしウィンドウによる下層ウィンドウ打ち抜き防止・フレーム間の全画面クリア、`TerminalBackend::image_rows`（FR-47：`--virtual-size` がビューポートを超えない場合もセル単位マウスの Y 座標がフレームの画像行数に一致し、最下行予約ありで行 23→y 450・なしで行 24→y 470）、`next_frame_size`（FR-48：画像行数がバックエンドの最下行予約規則に従う・Sixel の 6 の倍数切り捨て・グリッドとピクセルが同じでもセルサイズだけの変更で新しいフレームになる）、再描画要求（FR-49：クライアントのウィンドウ上やポインタグラブ中のホイール・パンニング開始・閉じるボタン・ドラッグ終了では `state.dirty` を設定せず、クライアントの commit・前面化・移動・リサイズ・最大化・パンニングでは設定する、`xdg_popup` / `wl_surface` の破棄は commit なしでも設定する）、非乗算アルファ変換の SIMD カーネルとテーブルの一致（FR-50：全アルファ × 全色値を 8 ピクセルグループの全レーンで、アルファ 0 / 255 / 半透明の全配置、0〜17 ピクセルと端数バイトで範囲外を変更しないこと）、部分再描画（FR-51：共有メモリの実サーフェスを含む固定シードの操作列で、ピクセルとダメージ矩形が全画面の再描画とバイト単位で一致・変化がなければ何も描かない、スケール 0.25〜4 と `wp_viewporter` の切り出し・バッファの回転と反転での 1 px のダメージ、装飾の描画範囲、変化のない描画が続いたときだけ間隔を空ける `RenderPacer`、`TERMWAY_RENDER=full` の判定と無効化したレンダラの全画面再描画） |
| `tests/unit_config.rs` | 8 | `config.toml` 純粋 Rust サブセット構文解析・厳格バリデーション（セクション・範囲・型検証）・XDG/HOME 既定パス・CLI > Env > File > Default 優先順位階層・`virtual_size` 解決検証、`transparent` の CLI > File > Default 優先順位・参照元・型検証、`kitty_placement_id` の `TERMWAY_KITTY_PLACEMENT_ID` > File > Default (`"auto"`) 優先順位・型検証、`TERMWAY_*=0` ブール環境変数パース回帰検証 |
| `tests/unit_session.rs` | 10 | ハイブリッド D-Bus セッション起動、Snap コマンド判定（ELF ヘッダ除外・4KB 先頭読込上限）・PATH シムルーティング、`--no-host-keyring` 時のホスト Ambient D-Bus / シム遮断、Polkit エージェント検出、コマンド存在性検証、`/tmp/.X11-unix` 自動生成 (`0o1777`)・書込検査 |
| `tests/unit_kitty_partial_overlays.rs` | 27 (+1 ignored) | ミニ Kitty デコーダ（`KittyScreen`）および WezTerm セルモデル（`WezCells`）による画面再構成検証：複数オーバーレイ部分転送（ADR-0006）の 8 シナリオ（実解像度 2570x1334）と 600 フレームのランダムダメージでの残像ゼロ検証、画像 ID 付きコマンドの `q=2`・同一 z のオーバーレイ非重複・`a=d` / `a=f` 不使用検査、同形疎ダメージでのリベース非発生、スロット非再利用、JPEG 単一オーバーレイ維持、および WezTerm の `p=1` 倍増再現と `p=` 省略時の非複製検証。`bench_kitty_partial_scenarios`（`--ignored --nocapture`）はシナリオ別の bytes/frame・リベース数・エンコード時間を出力。透過モードのタイル転送（ADR-0010）：`KittyScreen` の非乗算アルファ「over」合成（3 種類の端末背景、`ESC[2J` が画像を消す／消さない 2 モデル）による 8 シナリオのアルファ版の完全一致（zlib・`--no-compress`）、タイルの画像 ID（`16+n`）・位置・`z`・サイズ、ダメージに触れたタイルのみの再送、全タイル再送の契機（`damage: None`・`needs_clear`・`reset()`・ジオメトリ変更）、グリッド外タイルの透明ダミー無効化、SHM・JPEG・非整列・1024 タイル超での全画面フレーム維持、全画面フレームとの相互切替（`i=1`・オーバーレイの無効化）、`p=` 省略時の WezTerm セルあたり 1 画像、アルファ 0 のタイル、不透明オーバーレイ比の帯域上限の検証。同ベンチマークはタイルサイズ別（16x4 / 8x4 / 16x2 / 8x2）の不透明オーバーレイ・全画面フレームとの bytes/frame・エンコード時間の比較も出力 |
| `tests/unit_kitty_encoder.rs` | 28 | Kitty フルスクリーン RFC 1950 zlib 圧縮 (`o=z`)・4096B チャンク分割・ラウンドトリップ解凍検証、複数オーバーレイ部分矩形プレースメント転送・デコード検証、`XTVERSION` / Secondary DA バリア / `p=1` 省略・`TERMWAY_KITTY_PLACEMENT_ID` 環境変数・SSH 越し Kitty 信頼判定分岐検証、ローカル POSIX 共有メモリ転送 (`t=s`) ＆ `Drop` 時自動アンリンク・SSH ガード、`--no-compress` 無圧縮 `f=32` 検証、大面積更新時フルフレームフォールバック、定点動画の無制限連続部分転送、解像度変更ガード、端末合成シミュレータによるピクセルレベル残像完全ゼロ検証、Kitty-JPEG (`f=101`) フルスクリーン/部分プレースメント/透過ダミー保護検証、品質設定検証、1080x720 パフォーマンス検証 |
| `tests/unit_sixel_encoder.rs` | 9 | Sixel AVX2 / ARM NEON SIMD 減色・6行バンド走査・単色バンド高速パス・RLE 圧縮・非8倍数幅エッジケース、6行バンド差分キャッシュ (`SixelStreamEncoder`)、適応 256 色 Median-Cut パレット (`--sixel-palette adaptive`) による MSE 低減とヒステリシス制御検証、1080x720 パフォーマンス検証 |
| `tests/unit_damage_tracker.rs` | 12 | 32x32 タイル FNV-1a ハッシュ比較、AVX2 / ARM NEON SIMD 端数タイル一致検証、RGB565 量子化マスクノイズ除去検証、リセット・リサイズ検証、2D 隣接タイル結合 & 50% 閾値、SIMD タイルハッシュ拡散強化検証、`Framebuffer` 非整列/オーバーフロー/短縮バッファ耐性・`compute_tile_hash_at` 境界検証、`TileSet` の矩形が重ならずに領域を覆うこと、`track_damage_in` が領域内のタイルだけを走査し画面サイズの異なる集合では全タイルを走査すること（FR-51） |
| `tests/unit_sgr_mouse.rs` | 7 | SGR 1006 クリック・ドラッグ・リリース・垂直/水平ホイール（Up/Down/Left/Right）・修飾キー・高値座標パース・不正シーケンス耐性検証 |
| `tests/integration_pipeline.rs` | 13 | Framebuffer → DamageTracker → Kitty エンコード結合検証、マウス座標変換、プロトコル自動検出、Kitty-JPEG 自動プローブおよびフォールバック検証、SGR-Pixels (1016h) 端末サポート検出と Zellij 内での SGR 1006 自動フォールバック（空値ガード含む）、`--version` / `-V` 検証、CLI 引数バリデーション検証、`--query` 診断レポート ＆ `--config` 有効設定・参照元ダンプ出力検証、`--transparent` の Sixel・JPEG 併用時の標準エラー警告検証 |
| `tests/unit_keyboard.rs` | 14 | UTF-8 文字、矢印キー、Ctrl 制御文字、Shift/Ctrl 修飾キー付きカーソル・選択キー、Alt/Super 修飾キー（CSI u・CSI 1;N・CSI N;M ~・レガシー Alt・不完全 CSI ガード）、日本語 UTF-8 複数バイト解析、不正 UTF-8/中断 CSI リカバリ＆誤 DA シーケンス無視、Kitty Keyboard Protocol (CSI u) 解析検証、Caps Lock / Num Lock ビット付きの矢印・Home・End・`~` 系キーがロックなしと一致すること（Shift / Alt / Ctrl / Super の全組み合わせ）、Alt / Super 付きキーの evdev コード、テンキーのコードと通常キーの一致、数値比較への変更で影響を受けてはならないシーケンス（F11 / F12、BackTab、端末応答、modifyOtherKeys、パラメータが 3 つ以上のシーケンス）の検証 |
| `tests/unit_secret_bridge.rs` | 10 | D-Bus Secret Service (`org.freedesktop.secrets`) メッセージエンディアン解析・境界安全性・メソッド/シグナル Allow-list ポリシー・超過メッセージ（>4 MiB）ドレイン継続・TTL 回収・双方向リレー・接続/呼出タイムアウト検証 |
| `tests/unit_terminal.rs` | 19 | 端末サイズフォールバック、セル→ピクセル変換、厳格 `16t`/`14t` サイズ応答パーサ検証、TerminalBackend モード名検証、`RawModeGuard` RAII 安全性検証、シグナル終了フラグ & 生端末復元検証、`SIGWINCH` 後のセルサイズ再問い合わせ状態機械 `CellSizeQuery`（FR-48：起動時の待ち受けと両応答の受理、再問い合わせはセル応答のみで最初の応答で閉じる、タイムアウト、固定セルサイズでは送らず応答も無視、`SIGWINCH` が 150 ms 途絶えてから再送しウィンドウのドラッグでは 1 件だけ、応答待ちの間の `SIGWINCH` は応答またはタイムアウトで再送、起動時の待ち受け中の `SIGWINCH`、5 秒を超えて遅れた応答が次の問い合わせの応答として扱われる既知の制限）と `size_after_winch`（既知のセルサイズを保持し Zellij のホスト寸法を使わない）の検証 |
| `tests/unit_trace.rs` | 10 | 32B 固定長構造体検証 (TRC-001)、リングバッファ overflow & drop-oldest 順序検証 (TRC-001)、1-based Perfetto `tid` マッピング・Chrome Trace Event JSON および `.gz` 圧縮出力（`--no-default-features` 用 pure-Rust RFC 1952 GZIP フレーミング・`0o600`/symlink 拒否含む）(TRC-001)、`frame_id` 跨スレッド非同期フロー & `BackendDrop` 原因追跡 (TRC-002)、高頻度マウスインプレース共結成 & `--trace-no-input` ゲート (TRC-003)、連番スナップショットローテーション & CLI パース (TRC-004)、WM 状態遷移カウンタトラック (`win_{id}_state`: 1→2→0→1) およびライフサイクルイベント (TRC-005) |
| `tests/system_e2e_gui.rs` | 2 | Smithay コンポジタ描画 → DamageTracker → Kitty エンコード → SIMD BGRX 変換 E2E パイプライン検証、テストドライバ JSON ダンプ検証 |
| `tests/unit_vectored.rs` | 6 | `writev_all` / `writev_all_cancellable` によるゼロコピー scatter-gather 出力検証 (PIP-001): 複数スライス結合完全性、空/単一スライス、1MB 超大容量ペイロード、ノンブロッキング `EAGAIN` リカバリ・タイムアウト上限・キャンセルフラグ即応検証 |
| `tests/unit_jpeg_simd.rs` | 9 | SIMD JPEG ビット完全一致差分検証 (PIP-002 / INV-4): 4:2:0 / 4:2:2 / 4:4:4 / auto サブサンプリング・多解像度 (1x1 〜 1080p)・任意部分矩形・全品質 (1..100)・10,000 ランダムブロック単体での 2D FDCT & 量子化一致、`TERMWAY_JPEG_SIMD=0` 環境変数検証、`encode_subimage_into` 境界・オーバーフロー・`65535` 上限検証 |
| `tests/unit_pipeline.rs` | 10 | Double-Buffering パイプライン検証 (PIP-003〜005): 順序保証・エンコード後非欠落 (INV-1)、人工遅延下でのパイプライン並列性 (PIP-004)、シャットダウン安全性・冪等 `shutdown()`・同期描画ブラケット `?2026` 整合性 (INV-5)、制御キュー (`TerminalControlSender`) による OSC 2/22/52 出力、書込タイムアウト時の `write_errors` 計上・終了保証、`TERMWAY_PIPELINE=serial` フォールバック、`set_kitty_transparent` による部分オーバーレイ無効化とタイル転送（ADR-0010：整列フレームは画像 ID 16 以上のタイルのみで、小さな更新は触れたタイルだけ。非整列フレームは `i=1` のみ。直列パイプラインも同じ）、透過モードの `needs_clear` 接頭辞が `a=d` を含まず全タイルを再送することの検証、セルサイズだけの変更（フォント変更、FR-48）で全タイルを再送し各タイルが新しいセルにちょうど一致することの検証 |
| `tests/unit_gpu_dmabuf.rs` | 9 | GPU/dmabuf 機能プローブ安全性、線形 `Argb8888`/`Xrgb8888`/`Abgr8888` + `Y_INVERT` dmabuf リードバック＆バッファ容量再利用、`memfd` 切り詰め時の非 `SIGBUS` エラー、非 DRM 通常ファイル/FIFO の即時拒否、`i32`/オーバーフロー境界検証、LRU キャッシュ上限追い出し、既定 CPU モード時の `DmabufGlobal` 非公開および `--gpu` オプトイン・フォールバック、CLI > Env > `config.toml` 優先順位検証 |
| `tests/perf_pipeline.rs` | 3 | パイプライン段別ベンチマーク検証、JPEG 1080p スカラー vs AVX2/NEON SIMD 速度比ベンチマーク、Kitty 1080p ローカル転送 (`o=z` vs `f=32` vs `t=s` SHM) 比較ベンチマーク |
| `tests/perf_terminal_profiles.rs` | 2 | 端末プロファイル（Local Kitty SHM / SSH Kitty zlib / SSH WezTerm `p=` 省略 / Kitty 透過タイル / SSH Kitty JPEG / Sixel rgb332 / Sixel adaptive）× 実利用ワークロード（IDE 入力＋ステータスバー / ブラウザスクロール / ウィンドウ内動画 / 全画面再描画）の Damage・Encode 平均/p95/p99・KB/frame・30fps 換算 Mbps 計測マトリクス（決定論的アサーション: WezTerm の `p=` 非送出・疎更新 ≪ 全画面・SHM < zlib・動画で JPEG < zlib・透過タイルの差分再送）、および実 `TerminalBackend`（Encode + Write スレッド・`writev`）を無制限／帯域制限（20〜50 Mbps）パイプへ流す E2E 計測（`?2026h`/`l` 整合 INV-5・書込エラー 0・描画＋ドロップ＝投入フレーム数） |

### 3.1 端末プロファイル別性能計測の実行方法

```bash
# 表形式の計測結果を表示（CI でもフレークしない決定論的アサーションのみで合否判定）
cargo test --release --test perf_terminal_profiles -- --nocapture

# 解像度・反復回数の変更と JSON 保存（前後比較用）
TERMWAY_BENCH_RES=1920x1080 TERMWAY_BENCH_ITERS=10 \
TERMWAY_BENCH_JSON=/tmp/perf.json \
  cargo test --release --test perf_terminal_profiles -- --nocapture
# → /tmp/perf.json（エンコードマトリクス）と /tmp/perf.json.pipeline（バックエンドパイプライン）

# ローカルにインストール済みの実端末（kitty / wezterm / ghostty / foot / xterm）を順に起動して
# `termway --profile` を集計（GUI セッション必須。CI では実行しない）
scripts/bench_terminals.sh --duration 12 --client glxgears

# 今いる端末（例: Windows の WezTerm から SSH 接続した先）だけを計測。ホストにディスプレイ不要
scripts/bench_terminals.sh --here --label wezterm-ssh --client xeyes
```
