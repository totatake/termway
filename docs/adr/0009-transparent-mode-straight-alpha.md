# ADR-0009: 透過モード（`--transparent`）における非乗算アルファ出力と部分オーバーレイの無効化

* **ステータス**: 承認済 (Accepted)。§2.4 の「変化があるたびに全画面フレームを再送」は [ADR-0010](0010-transparent-mode-cell-aligned-tiles.md) により改訂（PTY 転送ではセル境界に整列したタイルのうち、変化に触れたものだけを再送。SHM 転送とセルグリッドに整列しないフレームは全画面フレームのまま）。§2.3 の「毎フレーム画面全体をクリアしてから描画するため」という前提は [ADR-0011](0011-partial-redraw-of-the-changed-area.md) により改訂（クリア・描画・変換を、変化した領域の互いに重ならない矩形に限定）
* **日付**: 2026-12-14
* **対象コンポーネント**: `src/compositor/renderer.rs` (`TermwayRenderer::set_transparent`, `unpremultiply_rgba_in_place`), `src/compositor/mod.rs` (`TermwayCompositor::new`), `src/backend/terminal.rs` (`TerminalBackend::set_kitty_transparent`), `src/config.rs`, `src/main.rs`, `tests/unit_compositor.rs`, `tests/unit_config.rs`
* **関連文書**: [ADR-0006: 複数の互いに素な部分オーバーレイ（最大 8 個）による Kitty 差分転送の帯域削減](0006-multiple-disjoint-partial-overlays.md)（本 ADR の透過モードでは部分オーバーレイ `i=2..9` を無効化する）、[ADR-0008: 設定読込の優先順位階層](0008-config-file-precedence.md)

---

## 1. コンテキストと課題 (Context)

termway はデスクトップ背景を不透明な灰色（`0.08, 0.08, 0.10, 1.0`）でクリアしていたため、ウィンドウが半透明の背景（例: `background-color: rgba(...)` を使う GTK テーマ）を描いても、Kitty へ送る画像は常に不透明でした。Kitty は画像をテキストより背面（`z=-2147483648`）に配置するので、画像のアルファがそのまま届けば、透明な部分に端末自身の背景が見えるはずです。

これを実現するには以下の制約がありました：
1. Pixman の描画バッファ（`Abgr8888`）は乗算済みアルファ（premultiplied）だが、Kitty の `f=32` は非乗算（straight）RGBA を要求する。変換しないと半透明部分が暗く表示される。
2. ADR-0006 の部分オーバーレイは、ベース画像（`i=1`）の古い内容の上に重ねて配置する。オーバーレイが半透明だと、その下の古いベース画像と合成されて残像（ハロー）が生じる。
3. JPEG（`f=101`）と Sixel はアルファチャンネルを持たない。
4. 描画・エンコードのホットパスでヒープ確保をしない不変条件を守ること。
5. 透過を使わない既存ユーザーの出力（帯域・見た目）を変えないこと。

## 2. 決定事項 (Decision)

### 2.1 オプトインの有効化
* CLI フラグ `--transparent` / `--no-transparent` と `config.toml` のキー `transparent`（bool）で制御する。優先順位は CLI > ファイル > デフォルト（`false`）で、環境変数は設けない（[ADR-0008 §2.4](0008-config-file-precedence.md)）。解決結果は `--query` に `transparent` として参照元付きで表示される。
* 未指定時の描画・エンコード経路は従来と同一とする。

### 2.2 アルファ 0 による背景クリア
* 透過モードでは、全画面の背景クリア色を `Color32F::TRANSPARENT`（RGBA すべて 0）とする。ウィンドウが描いたアルファ値はそのまま残り、ウィンドウのない領域はアルファ 0 になる。
* 最初のバッファが届く前のウィンドウ（サーフェスなし）は、通常モードでは不透明なプレースホルダでクリアするが、透過モードではクリアしない。`Operation::Src` のアルファ 0 クリアは下にあるウィンドウまで透明に打ち抜いてしまうため。
* SSD 装飾・ビューポートインジケータ・スプラッシュなど termway 自身の描画はアルファ 255 の色だけを書くため、不透明のまま保たれる。

### 2.3 非乗算アルファへのインプレース変換
* フレーム末尾（装飾・インジケータ・スプラッシュの描画後）で、`unpremultiply_rgba_in_place` が Pixman バッファを非乗算 RGBA へその場で変換する（$c' = \min(255, \lfloor (c \cdot 255 + a/2) / a \rfloor)$）。アルファ 0 と 255 のピクセルは変換を省略する。除算はコンパイル時に生成する 256×256 の静的テーブル `UNPREMULTIPLY`（64 KiB、ヒープ確保なし）の参照に置き換え、1920x1080 でピクセルの 68% が半透明のフレームの変換時間を約 5.2ms から約 1.3ms に短縮した。
* 変換は SIMD カーネルで行う（FR-50、2026-12-22 追記）。x86_64 では AVX2 と FMA を実行時に検出して 8 ピクセルずつ、aarch64 では NEON で 4 ピクセルずつ、$\lfloor (c \cdot 255 + \lfloor a/2 \rfloor) \cdot (1/a) + 0.001 \rfloor$ を `f32` で計算し、255 に制限する。商が 256 未満の範囲では `f32` の誤差は $10^{-4}$ 未満で、整数でない商と次の整数との差は $1/254$ 以上あるため、結果はテーブルとバイト単位で一致する。グループ内の全ピクセルがアルファ 0 / 255 なら省略し、混在するグループではそのピクセルだけ元の値を残す。テーブルは非対応 CPU と端数のピクセルに使う。半透明テーマの実フレーム（2560x1312、ピクセルの約 91% が半透明）の変換時間は約 3.2ms から約 1.3ms に短縮した（AMD EPYC Genoa。NEON の速度は実機で未計測）。
* 毎フレーム画面全体をクリアしてから描画するため、同じピクセルが 2 回変換されることはなく、インプレース変換は安全である。追加バッファは確保しない。
* 変換はレンダラ（`TermwayRenderer::render`）で行うため、Kitty の全転送経路（zlib `o=z`、`--no-compress`、SHM `t=s`）と F12 スクリーンショット（PNG は非乗算 RGBA）が同じ非乗算ピクセルを受け取る。

### 2.4 部分オーバーレイと JPEG の無効化
* `TerminalBackend::set_kitty_transparent(true)` により、Encode スレッド（直列パイプラインを含む）が毎フレーム `KittyStreamEncoder::set_enable_partial(false)` を呼ぶ。`--adaptive` は部分矩形の面積閾値を変えるだけで、オーバーレイを再有効化しない。変化があるたびに全画面フレーム（`i=1`, `f=32`）を再送する。
* JPEG（`f=101`）はアルファを持たないため無効化する。JPEG の要求（`--jpeg`、`TERMWAY_KITTY_JPEG`、`config.toml` の `jpeg`）は転送モードの選択より前に破棄するため、SHM・`--no-compress`・zlib は JPEG を要求しなかった場合と同じ優先順位で選ばれ、JPEG の自動プローブも行わない。JPEG を明示的に要求した場合は、起動前に標準エラーへ `Warning: --jpeg is disabled with --transparent (JPEG has no alpha channel).` を出力する。

### 2.5 Sixel
* Sixel はアルファを持たないため、Sixel 選択時（`--sixel` 指定時および自動判定時）は `--transparent` を無視し、起動前に標準エラーへ `Warning: --transparent requires the Kitty graphics protocol and is ignored with Sixel (no alpha channel).` を出力する（`--sixel --jpeg` の警告と同じく `main.rs` のプロトコル決定直後）。

## 3. 検討した代替案 (Alternatives Considered)

### 代替案 A: 完全に不透明な矩形に限って部分オーバーレイを使う
* **内容**: ダメージ矩形内のピクセルがすべてアルファ 255 のときだけ ADR-0006 のオーバーレイを使い、半透明を含む矩形は全画面フレームで送る。
* **判断**: 将来の最適化として保留。オーバーレイの吸収・リベース規則（ADR-0006 §2.2〜2.4）に不透明判定を組み込む必要があり、残像の検証（`unit_kitty_partial_overlays`）も透過ケースへ拡張しなければならない。まずは正しさを優先し、帯域コストは opt-in の利用者だけが負う形とした。

### 代替案 B: エンコーダ側で非乗算へ変換する
* **内容**: `KittyStreamEncoder` がピクセルを受け取った後に変換する。
* **却下理由**: 乗算済みという形式は Pixman レンダラの性質であり、エンコーダの入力契約（非乗算 RGBA）を変えずに済むのはレンダラ側である。エンコーダ側では zlib・無圧縮・SHM の各経路に変換を入れる必要があり、F12 スクリーンショットは別途変換が必要になる。

### 代替案 C: 常に透過で出力する
* **却下理由**: 部分オーバーレイと JPEG が使えなくなり、透過を必要としない利用者（特に SSH 越し）の帯域が大きく増える。Sixel では意味がない。既存の出力を変えないという制約 5 に反する。

## 4. トレードオフと背反 (Consequences & Trade-offs)

### 肯定的な結果 (Positive)
* 半透明テーマのウィンドウや、ウィンドウのない領域に Kitty 自身の背景が表示される。
* 変換はヒープ確保なしのインプレース処理で、アルファ 0 / 255 のピクセルは分岐 1 回で済む。
* `--transparent` 未指定時の出力はバイト単位で従来と同一。

### 否定的な結果・制約 (Negative / Trade-offs)
* 部分オーバーレイが使えないため、変化のたびに全画面 `f=32` を再送する（`--no-compress` でなければ zlib 圧縮、SHM が有効ならローカル共有メモリ）。SSH 越しで頻繁に更新するアプリでは帯域増加が目立つ。
* JPEG が使えないため、動画再生などで JPEG の帯域削減（ADR-0005）を得られない。
* 8 ビットの乗算済み値から非乗算へ戻す際、アルファが小さいほど色の量子化誤差が大きくなる（テストでは $\lfloor 255 / 2a \rfloor + 1$ 以内であることを確認）。
* Kitty Graphics Protocol 専用。Sixel 端末では効果がない。

## 5. 検証 (Verification)

* `tests/unit_compositor.rs::test_unpremultiply_rgba_in_place`: アルファ 0 / 255 のピクセルが変化しないこと、半透明ピクセルの変換値、不正な乗算済み値（$c > a$）の 255 への飽和、全アルファ（1〜254）× 全色値でのテーブル値と丸め付き除算の完全一致、往復誤差が量子化誤差以内であることを検証する。
* `tests/unit_compositor.rs::test_unpremultiply_simd_groups_match_the_table`: SIMD カーネルの出力がテーブルの式と一致することを、全アルファ × 全色値（3 チャンネルとも異なる値、8 ピクセルグループの全レーン）、アルファ 0 / 255 / 半透明の全 6,561 配置、0〜17 ピクセルと端数バイト（範囲外のバイトが変化しないこと）で検証する。
* `tests/unit_compositor.rs::test_transparent_render_clears_to_alpha_zero`: 既定では全ピクセルが不透明、透過モードではデスクトップとサーフェスのないウィンドウ本体がアルファ 0、SSD 装飾が不透明で、アルファが 0 か 255 以外にならないことを検証する。
* `tests/unit_config.rs::test_transparent_precedence_cli_file_default`: デフォルト `false`、ファイル > デフォルト、CLI (`--transparent` / `--no-transparent`) > ファイルの優先順位と参照元、型不一致（`transparent = 1`）のエラーを検証する。
* `tests/unit_compositor.rs::test_transparent_surfaceless_window_does_not_punch_through_windows_below`: 最初のバッファが届く前のウィンドウが、下にあるウィンドウの不透明なピクセルをアルファ 0 にしないことを検証する。
* `tests/unit_compositor.rs::test_transparent_render_clears_previous_frame`: 同じレンダラでウィンドウを移動して 2 回描画し、前フレームの装飾がアルファ 0 に戻ること（インプレース変換の前提である毎フレームの全画面クリア）を検証する。
* `tests/unit_pipeline.rs::test_kitty_transparent_disables_partial_overlays`: `TerminalBackend::set_kitty_transparent(true)` では小さな更新でも `i=1` の全画面画像だけが送られ、フラグなしの対照では部分オーバーレイ（`i=2`）が使われることを検証する。
* `tests/integration_pipeline.rs::test_cli_transparent_warns_on_stderr_when_alpha_is_unavailable`: `--transparent` と Sixel、または JPEG の併用時に標準エラーへ警告が出ること、Kitty 単独では警告が出ないことを検証する。
* 実機確認: 背景を 60% 透過にした GTK テーマで `termway --transparent --kitty --no-jpeg --no-compress --no-shm` の出力を `script` で記録し、`i=1,f=32` のフレームを復号した結果、ウィンドウ背景のアルファは 153（色 (45,52,63)、テーマ指定 (46,52,64) との差は量子化誤差）、テキスト等の不透明ピクセルはアルファ 255、部分オーバーレイ（`i=2..9`）の送出は 0 件だった。同条件で `--transparent` を外すと全ピクセルがアルファ 255 で、部分オーバーレイも従来どおり送出された。ウィンドウのない領域のアルファ 0 は `test_transparent_render_clears_to_alpha_zero` で検証する。
