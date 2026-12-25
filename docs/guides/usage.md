# 利用ガイド (`termway`)

`termway` の対応端末、基本的な使い方、CLI オプション・`TERMWAY_*` 環境変数リファレンス、ショートカット、Perfetto トレース手順、およびトラブルシューティングをまとめます。

## 1. 対応端末とプロトコル自動判定

- **Kitty Graphics Protocol 対応端末**: Kitty, Ghostty, WezTerm, Noctty など（`--kitty` で強制可）
- **Sixel 対応端末**: Windows Terminal, iTerm2, Foot, mlterm, RLogin, VS Code 統合ターミナルなど（`--sixel` で強制可）
- 端末別の詳細な機能対応一覧（SHM `t=s` / JPEG `f=101` / SGR-Pixels `1016h` / OSC 22 / OSC 52 / CSI u / 推奨 `config.toml` 例）は **[端末互換性マトリクス (`terminal-matrix.md`)](terminal-matrix.md)** を参照してください。
- 端末の診断レポートを確認する場合:
  ```bash
  termway --query
  ```

---

## 2. 基本操作と代表例

```bash
# 内蔵 GTK3 デモアプリ起動
termway --demo

# 任意 GUI アプリを起動 (Wayland / X11 / Snap 対応)
termway -- firefox
termway -- gvim
termway -- gparted

# Sixel 指定や HiDPI スケール・セルサイズ指定
termway --sixel --scale 1.5 -- firefox
termway --cell-size 10x22 -- gvim
```

### ショートカットキー・連携機能

| 操作 | 機能 | 説明 |
| :--- | :--- | :--- |
| `Ctrl-Q` | 安全終了 | アプリケーションを終了し、端末 Raw モードと画面状態を復元 |
| `F12` | スクリーンショット | 現在の GUI フレームを PNG 保存（`TERMWAY_SCREENSHOT_DIR` で保存先変更可） |
| `Ctrl-C` / 選択 | クリップボード送信 | OSC 52 経由でホスト OS クリップボードへコピー（`--no-osc52` で無効化可） |
| `Ctrl-V` / 貼付 | クリップボード貼付 | Bracketed Paste 経由でマルチバイト文字を含めて入力 |
| マウス中クリック | Primary Selection | Wayland Primary Selection のテキストを即時貼り付け |

---

## 3. CLI オプション・環境変数リファレンス

| オプション | 主な対応環境変数 | 説明 | デフォルト |
| :--- | :--- | :--- | :--- |
| `--config <PATH>` | `TERMWAY_CONFIG` | TOML 設定ファイル読込（優先順位: CLI > 環境変数 > ファイル） | `~/.config/termway/config.toml` |
| `--kitty` / `--sixel` | `TERMWAY_FORCE_PROTOCOL` | 描画プロトコルを明示指定 | 自動検出 |
| `--jpeg` / `--no-jpeg` | `TERMWAY_KITTY_JPEG` | Kitty `f=101` JPEG 拡張の有効/無効 | 自動プローブ |
| `--jpeg-quality <1-100>` | `TERMWAY_JPEG_QUALITY` | JPEG 圧縮品質 | `75` |
| `--jpeg-subsampling <MODE>` | `TERMWAY_JPEG_SUBSAMPLING` | JPEG サブサンプリング（`4:4:4`, `4:2:2`, `4:2:0`, `auto`） | `4:2:0` |
| `--sixel-palette <MODE>` | `TERMWAY_SIXEL_PALETTE` | Sixel パレット方式（`rgb332` または `adaptive`） | `rgb332` |
| `--shm` / `--no-shm` | `TERMWAY_KITTY_SHM` | ローカル Kitty POSIX 共有メモリ転送（`t=s`）制御 | ローカル自動検出 / SSH 時は無効 |
| `--no-compress` | `TERMWAY_NO_COMPRESS=1` | Kitty PTY で無圧縮生 RGBA（`f=32`）転送 | 無効 |
| — | `TERMWAY_KITTY_PARTIAL=0\|1` | Kitty 部分オーバーレイ転送（`1` 有効 / `0` 無効）。Zellij 内では未指定時に `0`（全画面更新）へフォールバック | 通常 `1` / Zellij 内 `0` |
| — | `TERMWAY_KITTY_PLACEMENT_ID=0\|1` | Kitty 配置 ID（`p=1`）の付与。WezTerm（XTVERSION、応答がなければ `WEZTERM_PANE` / `TERM_PROGRAM` で検出）では省略（[ADR-0002 §8.5](../adr/0002-fixed-image-id-partial-placement.md)） | 自動（WezTerm のみ省略） |
| `--pixel-mouse` / `--no-pixel-mouse` | `TERMWAY_PIXEL_MOUSE=0\|1` | SGR-Pixels (`1016h`) 1px マウス追従制御。Zellij 内は 1016h 非対応のため自動ではセルモード | 自動検出（Zellij 内はセルモード） |
| `--no-host-keyring` | `TERMWAY_NO_HOST_KEYRING=1` | ホスト Secret Service キーリング中継およびホスト Ambient D-Bus / Snap ランチャーシムのルーティングを無効化 | 有効 |
| `--no-osc52` | `TERMWAY_NO_OSC52=1` | OSC 52 クリップボード同期を無効化 | 有効 |
| `--no-wm` | — | 内蔵 WM（装飾・タスクバー）を無効化し、ネストコンポジタ等向けに全画面表示 | 有効 |
| `--transparent` / `--no-transparent` | — | ウィンドウのアルファ値を Kitty へ渡し、透明な部分に端末の背景を表示（Kitty のみ。部分オーバーレイと JPEG を無効化。PTY 転送では変化に触れた 16x4 セルのタイルだけを再送し（[ADR-0010](../adr/0010-transparent-mode-cell-aligned-tiles.md)）、SHM 転送またはセルグリッドに整列しないフレームでは全画面 `f=32` を再送。Sixel では無視。[ADR-0009](../adr/0009-transparent-mode-straight-alpha.md)） | 無効 |
| `--no-polkit` | `TERMWAY_NO_POLKIT=1` | Polkit 認証エージェント自動起動を無効化 | 有効 |
| `--cell-size <WxH>` | `TERMWAY_CELL_SIZE` | セルピクセル寸法（例: `10x22`） | SGR 14t 自動測定 |
| `--width <PX>` / `--height <PX>` | — | 仮想ディスプレイ解像度（最大 `7680x4320`） | 端末から算出 |
| `--virtual-size <WxH>` | `TERMWAY_VIRTUAL_SIZE` | ビューポートパン用の仮想デスクトップ解像度（例: `1920x1080`） | 自動（ビューポート同一） |
| `--fps <FPS>` | `TERMWAY_FPS` | フレームレート上限 | `30` |
| `--scale <FACTOR>` | — | Wayland 出力スケール（`0.25`〜`4.0`） | `1.0` |
| `--hud` | — | FPS・エンコード・帯域・`Ovf` オーバーレイ表示 | 無効 |
| `--adaptive` | `TERMWAY_ADAPTIVE=1` | FPS・JPEG 品質・部分矩形閾値の適応制御ループを有効化 | 無効 |
| `--profile` | `TERMWAY_PROFILE=1`, `TERMWAY_PROFILE_FILE` | パイプライン統計サマリー / JSON 出力 | 無効 |
| `--gpu` / `--no-gpu` | `TERMWAY_GPU=1` | 実験的 EGL/GBM + `zwp_linux_dmabuf_v1` リードバック有効化（オプトイン） | 無効（CPU Pixman） |
| `--gpu-device <PATH>` | `TERMWAY_GPU_DEVICE` | DRM レンダーノードの明示指定（例: `/dev/dri/renderD128`） | 自動検出 |
| `--trace` | `TERMWAY_TRACE=1` | Perfetto 互換タイムライントレース有効化 | 無効 |
| `--trace-file <PATH>` | `TERMWAY_TRACE_FILE` | 出力先（`.gz` 対応、`0o600` / `O_NOFOLLOW`） | `$XDG_RUNTIME_DIR/termway_trace-<pid>.json` |
| `--trace-buffer <N>` | `TERMWAY_TRACE_BUFFER` | スレッド毎リング容量（例: `64k`） | `65536` |
| `--trace-flush-secs <N>` | `TERMWAY_TRACE_FLUSH_SECS` | 連番スナップショット出力間隔（秒） | `0` (無効) |
| `--trace-no-input` | `TERMWAY_TRACE_NO_INPUT=1` | 入力イベント記録を抑制 | 無効 |
| `--no-splash` | — | 起動スプラッシュ非表示 | 無効 |
| `—` | `TERMWAY_NO_CURSOR_SHAPE=1` | OSC 22 カーソル形状同期を無効化 | 有効 |
| `—` | `TERMWAY_JPEG_SIMD=0` | SIMD JPEG を無効化しスカラー実装へ切替 | SIMD 有効 |
| `—` | `TERMWAY_PIPELINE=serial` | Double-Buffering を無効化し直列実行へ切替 | 並列有効 |

### 3.1 設定ファイル (`config.toml`) の書き方

CLI フラグや環境変数を毎回指定する代わりに設定ファイルを利用できます。優先順位は **`CLI フラグ > 環境変数 (TERMWAY_*) > config.toml > デフォルト値`** です（詳細は [ADR-0008](../adr/0008-config-file-precedence.md) を参照）。

- **探索順**: `--config <PATH>`（存在必須） → 環境変数 `TERMWAY_CONFIG`（存在必須） → `$XDG_CONFIG_HOME/termway/config.toml` → `~/.config/termway/config.toml`（既定パスは未存在でもエラーになりません）
- **構文**: `#` コメント、フラットな `key = value` 記述、`[display]` / `[protocol]` / `[performance]` / `[security]` / `[trace]` セクションの双方に対応し、キー名の `-` と `_` は同一視されます。未知のキーや範囲外値は起動時にファイルパスと行番号付きでエラーになります。

**例 1: `--no-wm` をデフォルトにする最小設定 (`~/.config/termway/config.toml`)**

```toml
[display]
enable_wm = false
```

**例 2: 全オプション設定テンプレート**

```toml
[display]
# width = 1280                # 320..=7680
# height = 720                # 240..=4320
# virtual_size = "1920x1080"  # --virtual-size
# cell_size = "10x20"         # --cell-size
fps = 30                      # 1..=240
scale = 1.0                   # 0.25..=4.0
enable_wm = true              # false で --no-wm 相当
transparent = false           # true で --transparent（--no-transparent で上書き可・Kitty のみ）

[protocol]
protocol = "auto"             # "auto" | "kitty" | "sixel"
jpeg = "auto"                 # true | false | "auto"
jpeg_quality = 75             # 1..=100
jpeg_subsampling = "4:2:0"    # "4:4:4" | "4:2:2" | "4:2:0" | "auto"
sixel_palette = "rgb332"      # "rgb332" | "adaptive"
shm = "auto"                  # true | false | "auto"
kitty_placement_id = "auto"   # true | false | "auto" (TERMWAY_KITTY_PLACEMENT_ID で上書き可)
no_compress = false           # true で --no-compress
pixel_mouse = "auto"          # true | false | "auto"

[performance]
hud = false                   # --hud
adaptive = false              # --adaptive
profile = false               # --profile
no_splash = false             # --no-splash
gpu = false                   # true で --gpu（実験的 EGL/GBM + dmabuf リードバック）
# gpu_device = "/dev/dri/renderD128"  # --gpu-device

[security]
no_host_keyring = false       # --no-host-keyring
no_osc52 = false              # --no-osc52
no_polkit = false             # --no-polkit

[trace]
trace = false                 # --trace
# trace_file = "/tmp/termway_trace.json"
trace_buffer = "64k"          # 数値または "64k", "1m" 等
trace_flush_secs = 0          # --trace-flush-secs
trace_no_input = false        # --trace-no-input
```

**反映確認・一時無効化**:

```bash
# 有効値と参照元（cli / env / file / default）を確認
termway --query

# 1回だけ ~/.config/termway/config.toml をバイパスして起動
termway --config /dev/null -- firefox
```

---

## 4. プロファイル・Perfetto トレース手順

詳細な仕様は [../design/trace/03-cli-and-env.md](../design/trace/03-cli-and-env.md) も参照してください。

```bash
TERMWAY_PROFILE_FILE=/tmp/profile.json \
TERMWAY_TRACE_FILE=/tmp/termway_trace.json.gz \
  ./target/release/termway --profile --trace -- firefox
```

出力された `/tmp/termway_trace.json.gz` は [ui.perfetto.dev](https://ui.perfetto.dev) にドラッグ＆ドロップして `frame_id` フローや `TIOCOUTQ`、`win_{id}_state` を確認できます。実行中に `kill -USR1 $(pgrep termway)` で時点スナップショットも保存可能です。

---

## 5. トラブルシューティング (FAQ)

### WSL2 (Ubuntu) で `/tmp/.X11-unix` 書込エラーが出て X11 アプリが起動しない
WSLg が `/tmp/.X11-unix` を読み取り専用（`ro`）でマウントしている場合、以下のコマンドで読み書き可能（`rw`）に再マウントしてください：

```bash
sudo mount -o remount,rw /tmp/.X11-unix
```

WSL2 起動時に自動適用するには `/etc/wsl.conf` に `[boot] command = "mount -o remount,rw /tmp/.X11-unix"` を追加します。

### Windows Terminal など SGR 1006 端末で小さいボタン（例: Chrome のタブ `[×]`）がクリックできない
Zellij の pane は SGR 1006 のセル座標のみを実装し `DECSET 1016h` に対応しません。termway は Zellij を検出すると外側端末（Ghostty 等）の環境変数が継承されていても自動でセルモードへ切り替えます。Zellij 上で部分オーバーレイ転送は Zellij の画像 ID 再マップによりスクロール時にちらつくことがあるため、`TERMWAY_KITTY_PARTIAL` 未指定時は全画面更新へフォールバックします。両方とも環境変数や `--pixel-mouse` で明示上書きできます。

SGR-Pixels (`DECSET 1016h`) に非対応の端末では、マウス座標が「クリックした文字セルの中央」へ量子化されます。端末のフォントセル高さ `cell_h` が UI ボタン高さ（`16px` 程度）より大きい場合（例: `cell_h = 20px`）、ボタンがセル境界を跨ぐ位置に配置されると上下どちらの行をクリックしても当たり判定を外れることがあります（特に `--no-wm` 時はタイトルバー分の `23px` オフセットが無くなるため発生しやすくなります）。

以下のいずれかで回避できます：
- **端末のフォントサイズを下げる（推奨）**: `cell_h <= 16px` になると、`--scale 1.0` のまま鮮明さと作業領域を保ってすべての `16px` ボタンにヒットします。
- **タブの中クリック / ショートカットを使う**: タブ全体が当たり判定になる中クリックや `Ctrl+W` でタブを閉じられます。
- **`--scale` を指定する（例: `--scale 1.25`）**: 論理セル間隔を `cell_h / scale` に縮小します（XWayland アプリの拡大描画により文字が少し甘くなる点および作業領域縮小とトレードオフになります）。
- **1px マウス対応端末を使う**: Kitty / WezTerm / Ghostty / Foot など SGR-Pixels (`1016h`) 対応端末では 1px 精度でクリックできます。
