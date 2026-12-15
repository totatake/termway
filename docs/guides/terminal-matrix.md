# 端末互換性マトリクス (`terminal-matrix.md`)

本ドキュメントでは、`termway` が各ターミナルエミュレータでどのグラフィックスプロトコル・入力拡張・エスケープシーケンスを使用するか、および端末ごとの固有仕様と推奨設定を一次情報（`termway` の実コード・機能クエリ挙動および実機検証結果）に基づいて整理します。

利用端末で実際に有効になっている機能を確認するには、以下を実行してください：

```bash
termway --query
```

---

## 1. 端末別プロトコル・機能対応一覧

### 1.1 自動判別・描画プロトコル

`termway` は起動時に `TERMWAY_FORCE_PROTOCOL` / `--kitty` / `--sixel` の指定を確認し、未指定時は環境変数（`TERM` / `TERM_PROGRAM` / 端末固有変数）による高速パスと `a=q` + `XTVERSION` (`\x1b[>0q`) + Primary DA (`\x1b[c`) プローブを組み合わせて描画方式を決定します（v0.30.0 以降、`XTVERSION` で Kitty / WezTerm / Ghostty / Noctty が判明した場合は SSH 越しでも自動的に Kitty を信頼し、VS Code / `xterm.js` の Sixel フォールバック保護と両立します。詳細は [`src/terminal/query.rs`](../../src/terminal/query.rs)）。

| 端末エミュレータ | 自動検出プロトコル | 併用可能プロトコル | Kitty `t=s` (ローカル SHM) | Kitty `f=101` (JPEG 拡張) | 同期描画 (`?2026h`/`l`) | 備考・自動判定トリガー |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Kitty** | Kitty | — | 対応 (`a=q` 応答時に有効) | 通常非対応 (`f=32,o=z` へ自動フォールバック) | 対応 | `KITTY_WINDOW_ID` / `KITTY_PID` / `TERM=*kitty*` |
| **Ghostty** | Kitty | — | 非対応 (`f=32,o=z` 等へ自動フォールバック) | 通常非対応 (`f=32,o=z` へ自動フォールバック) | 対応 | `GHOSTTY_RESOURCES_DIR` / `TERM=*ghostty*` / `TERM_PROGRAM=ghostty` |
| **WezTerm** | Kitty | Sixel (`--sixel`) | 対応環境あり（`a=q` 応答に追従） | 通常非対応 (`f=32,o=z` へ自動フォールバック) | 対応 | `WEZTERM_PANE` / `TERM_PROGRAM=WezTerm` / `XTVERSION`（倍増バグ回避のため `p=1` を自動省略） |
| **Noctty（本家）** | Kitty（DA/クエリ判定） | — | — | 非対応 (`f=32,o=z` へ自動フォールバック) | 対応 | 固定画像 ID（[ADR-0002](../adr/0002-fixed-image-id-partial-placement.md)）により連続描画安定化 |
| **Noctty（`f=101` JPEG 拡張フォーク）** | Kitty (`[Kitty-JPEG]`) | — | — | 対応（`i=32` クエリで自動検出） | 対応 | 実験的フォーク向け高圧縮パス |
| **Foot** | Sixel | Kitty（未優先） | — | — | 対応 | `FOOT_SERVER_SOCKET` / `TERM=foot*` |
| **Windows Terminal** | Sixel | — | 非対応 | 非対応 | 対応（新しめ）/ 無害無視 | `WT_SESSION` で高速 Sixel 判定 |
| **VS Code 統合ターミナル** | Sixel | — | 非対応 | 非対応 | — | `xterm.js` が `a=q` に誤って `OK` を返す偽陽性を回避し、`TERM_PROGRAM=vscode` / `VSCODE_*` で Sixel を優先選択（v0.22.0〜） |
| **iTerm2** | Sixel | — | 非対応 | 非対応 | 対応 | `TERM_PROGRAM=iTerm.app` で Sixel 判定 |
| **mlterm** | Sixel | — | 非対応 | 非対応 | — | `TERM=mlterm*` で Sixel 判定 |
| **RLogin** | Sixel | — | 非対応 | 非対応 | — | Primary DA (`?62;4;...c` の `4`) により自動検出 |
| **xterm** | Sixel（条件付き） | — | 非対応 | 非対応 | — | `xterm -ti vt340` 起動時に Primary DA の `4` を返して有効化 |
| **GNOME Terminal / VTE** | None（またはパッチ版 Sixel） | — | 非対応 | 非対応 | — | 標準 VTE は Sixel/Kitty 非対応（Sixel パッチ版のみ DA1 で Sixel 有効化） |

> [!NOTE]
> SSH セッション中（`SSH_CONNECTION` / `SSH_CLIENT` / `SSH_TTY` が存在する場合）は、ローカルとリモートで POSIX 共有メモリ空間が共有されないため、`query_kitty_shm_support()` は端末へ問い合わせず無条件で `t=s` SHM を無効化します（`--query` では `Disabled (SSH session)` と表示されます）。

---

### 1.2 入力・ウィンドウ連携エスケープ対応一覧

`RawModeGuard`（[`src/terminal/raw.rs`](../../src/terminal/raw.rs)）が起動時に有効化する各シーケンスと端末別の挙動は以下の通りです。

| 端末エミュレータ | マウス精度 | ホバー検出 (`?1003h`) | OSC 22 カーソル形状 | OSC 52 クリップボード | OSC 2 タイトル同期 | Kitty Keyboard (`>1u`) | セル計測 (`14t`/`16t` & `TIOCGWINSZ`) |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Kitty** | **1px (`1016h` SGR-Pixels)** | 対応 | 対応 | 対応（端末設定に依存） | 対応 | 対応 | `TIOCGWINSZ` / `14t` / `16t` 対応 |
| **Ghostty** | **1px (`1016h` SGR-Pixels)** | 対応 | 対応 | 対応 | 対応 | 対応 | `TIOCGWINSZ` / `14t` / `16t` 対応 |
| **WezTerm** | **1px (`1016h` SGR-Pixels)** | 対応 | 対応 | 対応 | 対応 | 対応 | `TIOCGWINSZ` / `14t` / `16t` 対応 |
| **Foot** | **1px (`1016h` SGR-Pixels)** | 対応 | 対応 | 対応 | 対応 | 対応 | `TIOCGWINSZ` / `14t` / `16t` 対応 |
| **Windows Terminal** | セル単位 (`1006h`) | 移動イベントは受信 | ホバー矢印など未表示（端末仕様） | 対応（比較的新しいビルド） | 対応 | 一部環境のみ | `TIOCGWINSZ` 未報告時は `14t`/`16t` または `--cell-size` |
| **VS Code 統合ターミナル** | セル単位 (`1006h`) | 対応 | 未反映の場合あり | 環境・設定依存 | 一部制御 | 一部のみ | 環境依存（異常時は `--cell-size` 指定推奨） |
| **iTerm2** | セル単位 (`1006h`) | 対応 | 一部対応 | 設定で有効化が必要 | 対応 | 設定次第 | `14t` / `TIOCGWINSZ` 対応 |
| **RLogin / mlterm / xterm** | セル単位 (`1006h`)（`xterm #359+` は `1016h` 可） | 対応 | `xterm` 等で対応 | 設定依存 | 対応 | 概ね従来エンコードへフォールバック | 端末ごとの報告値または `--cell-size` |

---

## 2. 端末ごとの固有注意点と推奨設定

### 2.1 Windows Terminal (Sixel)
1. **マウス座標がセル単位に量子化される (`1006h`)**
   - `DECSET 1016h` (SGR-Pixels) 非対応のため、マウス座標はクリックされた文字セルの中央に丸められます。
   - フォントセル高さ `cell_h` が 20px 前後のとき、Chrome タブの `[×]` ボタン（高さ約 16px）などがセル境界を跨ぐとクリックを外すことがあります（特に `--no-wm` 時はタイトルバーの縦オフセットが無くなり影響を受けやすくなります）。
   - **推奨対策**:
     - フォントサイズを下げて `cell_h <= 16px` にする（推奨：`--scale 1.0` のまま高精細）
     - タブは中クリックや `Ctrl+W` でも閉じられる
     - 必要に応じて `--scale 1.25` や `--cell-size` を調整する（[利用ガイド FAQ](usage.md#windows-terminal-など-sgr-1006-端末で小さいボタン例-chrome-のタブ-がクリックできない) 参照）
2. **ホバー時リサイズ矢印（OSC 22）**
   - Windows Terminal の Sixel 環境では OSC 22 カーソル形状変更が表示に反映されないことがあります（端末側仕様）。ウィンドウ操作やリサイズ自体は有効です。不要であれば `TERMWAY_NO_CURSOR_SHAPE=1` で無効化できます。

### 2.2 VS Code 統合ターミナル (`xterm.js`)
- `xterm.js` は Kitty Graphics クエリ（`a=q`）に対して `OK` を返しつつ実際の描画が行われないケースがあるため、`termway` は v0.22.0 以降 `TERM_PROGRAM=vscode` や `VSCODE_*` 環境変数を検知した場合に自動で **Sixel** を選択します。
- もし他のクラウド IDE（Theia 等）で同等の現象が出る場合は `--sixel` または `TERMWAY_FORCE_PROTOCOL=sixel` を指定してください。

### 2.3 Kitty / Ghostty / WezTerm / Foot（1px マウス対応端末）
- 既定で **SGR-Pixels (`DECSET 1016h`)** が有効になり、1px 精度でシークバーや極小ボタンを操作できます。
- tmux や古い PTY ラッパを経由して座標が乱れる場合のみ、`--no-pixel-mouse` または `TERMWAY_PIXEL_MOUSE=0` で従来のセル単位（`1006h`）に切り替えられます。
- ローカル環境で Kitty プロトコルを使用する場合、`t=s`（POSIX 共有メモリ転送）が利用可能な端末では Base64 エンコードと PTY 帯域をバイパスして低遅延描画を行います（強制無効化は `--no-shm`）。
- **WezTerm 固有の注意点**:
  - **配置 ID (`p=1`) の自動省略**: WezTerm は同一セルへのオーバーレイ再配置時に `p=` 付き下層画像を倍増させる不具合があるため、`XTVERSION`（応答が無い場合は `WEZTERM_PANE` / `TERM_PROGRAM` / `TERM`）で自動検出し、全配置から `p=` を省略します（[ADR-0002 §8.5](../adr/0002-fixed-image-id-partial-placement.md)）。`TERMWAY_KITTY_PLACEMENT_ID=0|1` で手動上書きも可能です。
  - **Windows 版 WezTerm + SSH**: PowerShell 等から Windows 標準 `ssh.exe` を実行すると ConPTY がエスケープシーケンスを遮断するため、`wezterm ssh user@host[:port]`（内蔵 SSH / `ssh_domains`）の利用を推奨します（Kitty Graphics を使用する場合は Nightly 系の新しいビルド推奨）。

### 2.4 Noctty（標準版 vs `f=101` 拡張版）
- `f=101` JPEG 拡張に対応するフォーク版では、起動時の `i=32` クエリにより自動検出され、`[Kitty-JPEG]` として最小帯域で動画・ブラウジングを描画します。
- 本家 Noctty や未対応端末では `f=32,o=z`（RGB565 量子化 + zlib-ng 圧縮）へ透過的にフォールバックするため、特別なフラグは不要です。

### 2.5 tmux / Zellij / SSH 越し運用
- **SSH 経由**:
  - `SSH_CONNECTION` 等を検知してローカル SHM (`t=s`) を自動無効化します。
  - 混雑回線では `--adaptive`（[`--profile`](usage.md#4-プロファイルperfetto-トレース手順) / `TIOCOUTQ` 連携による動的 fps・品質・部分矩形制御）と `--jpeg`（対応端末時）または `--jpeg-subsampling auto` の併用が有効です。
- **tmux / Zellij 内**:
  - 外側端末とマルチプレクサの双方が Graphics / SGR Mouse を透過できる必要があります。tmux でグラフィックスやタイトル・クリップボードシーケンスが止まる場合は `allow-passthrough on` や対応バージョンを確認してください。
  - Zellij 等のネストコンポジタ用途で組み込みウィンドウ装飾を消したい場合は `--no-wm`、または `~/.config/termway/config.toml` に以下を設定します：
    ```toml
    [display]
    enable_wm = false
    ```

---

## 3. 推奨 `~/.config/termway/config.toml` プリセット例

### ローカル Kitty / Ghostty / WezTerm（低遅延・高精細）
```toml
[display]
fps = 60
scale = 1.0

[protocol]
protocol = "kitty"
pixel_mouse = true
```

### SSH 越し Sixel 環境（Windows Terminal 等・帯域重視）
```toml
[display]
fps = 30
# Windows Terminal で小さいボタンが押しづらい場合は端末フォント縮小か scale 調整を検討
# scale = 1.25

[protocol]
protocol = "sixel"
sixel_palette = "adaptive"

[performance]
adaptive = true
```
