# termway: The Ultimate Terminal GUI Bridge

[English](README.md) | [日本語](README.ja.md)

ターミナル（端末エミュレータ）の画面内に、Wayland および X11 GUI アプリケーションを直接埋め込んで実行・操作できる高速ブリッジツールです。Smithay ベースの自立型ヘッドレスコンポジタと XWayland を内蔵しています。

![termway demo](docs/assets/demo.gif)

---

### 主な特徴

- **ターミナル画面内でのGUI実行**:
  - **Kitty Graphics Protocol** および **Sixel Graphics Protocol** を使用し、端末内に高精細な画像としてインライン描画。Windows Terminal や Mac の iTerm2 にも対応！
  - SSH の単一ポート（PTY 1本）のみが通る踏み台環境やクラウド、tmux セッション内でも、追加のポートフォワーディングやクライアント側XサーバーなしでGUIツールが利用可能。
- **フルマウス＆キーボード対話 (ホバー・リサイズ・カーソル形状同期 & 1px精度追従)**:
  - **xterm SGR 1006 マウスプロトコル (Any-event 1003h)** および **SGR-Pixels (DECSET 1016h)** に対応：Kitty、WezTerm、Foot、Ghostty などの対応端末では 1 ピクセル単位の高精度マウストラッキングを自動有効化し、YouTube のシークバーやスライダーなどの極小 UI も正確にクリック・ドラッグ可能！`1016h` 非対応の Zellij 内では SGR 1006 セルモードへ自動フォールバック。クリック、ドラッグ、ホイールスクロールに加えてマウスカーソルの移動（ホバー追従）を完全検知。
  - 端末起動時に **SGR 14t（Report text area size in pixels）** を自動送信してターミナルの物理フォントピクセルサイズをミリ秒単位で厳密に取得。Sixel時の1:1アスペクト比描画とピクセルパーフェクトな座標同期（ドリフト防止）を実現！
  - **OSC 22 マウスカーソル形状同期**: ウィンドウの枠線やリサイズハンドル（`nwse-resize`）、タイトルバードラッグ（`grab`）、ボタン（`pointer`）など、ホバー対象に応じてターミナルのマウスカーソル形状を動的に同期（`\x1b]22;<name>\x07`）。
  - **Kitty Keyboard Protocol**: プログレッシブなキーボード拡張（`\x1b[>1u`）をサポートし、標準端末との互換性を保ちながら修飾キーの組み合わせやエスケープシーケンスの曖昧性を解消。
  - Smithay `Seat` (Pointer / Keyboard) 経由で Wayland および XWayland クライアントへイベントを直接ディスパッチ。
  - 矢印キー、Ctrlキー、Enter/Tab/Backspace 等のキー入力もノンブロッキングで即時転送（1キー遅延なし）。
- **イベント駆動・タイル差分レンダリング (Damage Tracking)**:
  - `wl_surface.commit` やダメージ通知に連動する完全イベント駆動レンダリングにより、省電力・超低遅延化を実現。
- **ハイブリッド D-Bus セッションと Snap アプリ対応 (Firefox / gnome-terminal / gparted 対応)**:
  - **デュアル D-Bus 管理機構**: `gnome-terminal` などの単一インスタンス型アプリに対しては独立した専用 D-Bus セッションバスを起動し、ホスト側の常駐サーバーとの競合を防いで確実に Termway 内で起動。一方で Ubuntu 標準の Snap 版 `firefox` や `xdg-open` などの厳格なサンドボックス（`snap-confine`）アプリには、cgroup スコープ生成に必要なホストの `systemd --user` セッションバスを自動でルーティング。（設計判断・トレードオフの詳細は [ADR-0001](docs/adr/0001-hybrid-dbus-session-routing.md) を参照）
  - **Polkit 認証エージェント自動連携**: `policykit-1-gnome` または `lxpolkit` などの認証エージェントを自動検知してセッション内に常駐。`gparted` や `pkexec` などの管理者権限アプリの起動時に、ターミナル画面内にパスワード入力ダイアログが正しく表示されます。
- **組み込みウィンドウマネージャ (Openbox / Fluxbox スタイル)**:
  - 外部 WM プロセス不要で動作する内蔵フローティングウィンドウマネージャ。
  - スリムタイトルバー、1px シャープボーダー、各種ウィンドウ操作ボタン（閉じる `[×]`、最大化/復元 `[□]`、最小化 `[-]`）、右下リサイズハンドル、内蔵 8x8 ビットマップフォントによるタイトル描画。
  - ウィンドウの**最大化**（`[□]` ボタンまたはタイトルバーのダブルクリック）および**最小化**（`[-]` ボタンで最下部タスクバーへ退避）に完全対応。
  - 画面最下部のタスクバーに各ウィンドウがクリッカブルなチップ（`[1: アプリ名]` / `[1: アプリ名 _]`）として常駐し、マウスクリックで即座に最小化解除・最前面表示・最小化トグルが可能。
  - 画面枠クランプ機構により、端末サイズに応じた解像度自動補正とウィンドウはみ出し・右端/下部カットを完全に防止。
- **ホストOSとの双方向クリップボード同期 & Primary Selection (`Ctrl-C` / `Ctrl-V` / 中クリック)**:
  - OSC 52 および Bracketed Paste をサポート。ターミナル内 GUI アプリとホスト環境（Windows / macOS / Linux）の間で、日本語・マルチバイト文字を含むテキストの双方向コピー＆ペーストを完全サポート。
  - **Wayland Primary Selection** (`zwp_primary_selection_v1` / `gtk_primary_selection`) をサポートし、テキスト選択による即時コピーとマウス中クリックによる即時貼り付けに対応。
- **端末ウィンドウ・タブタイトルの動的同期 (OSC 2)**:
  - アクティブな GUI ウィンドウのタイトルを検知し、ホストターミナルのウィンドウ/タブタイトルへ自動反映（`\x1b]2;termway: <Title>\x07`）。終了時には元のタイトルを安全に復元。
- **ワンキースクリーンショット (`F12`) & 安全終了 (`Ctrl-Q`)**:
  - `F12` キーによる即時 PNG 画像キャプチャ保存。`Ctrl-Q` によるターミナル状態復元を伴う安全な終了。

---

## アーキテクチャ概要

```mermaid
flowchart LR
    subgraph ClientTerminal["Client Terminal (Kitty, WezTerm, WinTerminal, etc.)"]
        TermIn["stdin (SGR Mouse / Keys / 14t/16t)"]
        TermOut["stdout (Kitty or Sixel Protocol)"]
    end

    subgraph termway["termway (Smithay Wayland Compositor)"]
        subgraph SessionLayer["Session Management Layer"]
            Dbus["Hybrid D-Bus Manager (Isolated + Ambient)"]
            Polkit["Polkit Agent (gnome / lxpolkit)"]
        end

        subgraph TerminalLayer["Terminal Layer"]
            RawGuard["RawModeGuard (RAII)"]
            WinSize["TIOCGWINSZ / SGR 14t Parser"]
            Query["Capability Query"]
        end

        subgraph BackendLayer["Terminal Output Backend"]
            TermBackend["TerminalBackend (Non-blocking I/O)"]
            Encoder["Kitty / Sixel Encoder"]
        end

        subgraph CompositorCore["Smithay Core Engine"]
            Seat["Smithay Seat (Pointer & Keyboard)"]
            Renderer["TermwayRenderer (Pixman Headless)"]
            Damage["Damage Tracker / Compositing"]
        end

        subgraph XWaylandBridge["XWayland Integration"]
            XWayland["XWayland Server (:DISPLAY)"]
            Xwm["Internal XWM"]
        end
    end

    subgraph AppLayer["Client Applications"]
        WaylandApp["Wayland Native Apps (GTK, Qt, Firefox等)"]
        X11App["Legacy X11 Apps (xeyes, Tkinter等)"]
        PrivApp["Privileged Apps (gparted, pkexec等)"]
    end

    %% Session & IPC
    Dbus -.->|"Isolated Bus (gnome-terminal) / Ambient Bus (Snap Firefox)"| AppLayer
    Polkit <-->|"Authentication Agent"| PrivApp

    %% Inputs
    TermIn --> TermBackend
    TermBackend --> WinSize
    WinSize --> Seat
    Seat -->|"Wayland Pointer / Key Events"| WaylandApp
    Seat -->|"Forward via XWM"| XWayland
    XWayland <-->|"X11 Protocol"| X11App

    %% Outputs & Rendering
    WaylandApp -->|"wl_surface.commit"| CompositorCore
    X11App -->|"X11 Render"| XWayland
    XWayland -->|"wl_surface"| CompositorCore
    CompositorCore --> Renderer
    Renderer --> Damage
    Damage --> Encoder
    Encoder --> TermBackend
    TermBackend -->|"\\e_Ga=T... or \\eP7;1;q..."| TermOut
```

---

## 必要条件・環境

### 対応ターミナルエミュレータ
 
termway は高速グラフィックスプロトコル（**Kitty** および **Sixel**）の双方に対応しており、端末の応答に応じて自動判別またはオプション指定で描画を行います。
 
| グラフィックス方式 | ターミナルエミュレータ | 対応 OS | 備考 |
| :--- | :--- | :--- | :--- |
| **Kitty Graphics** | **Kitty** | Linux, macOS | 本家リファレンス実装 |
| | **Ghostty** | Linux, macOS | GPU 加速による超高速描画 |
| | **WezTerm** | Windows, Linux, macOS | Kitty グラフィックス完全対応 |
| | **Foot** | Linux (Wayland) | 高速 Wayland ネイティブ端末 |
| **Sixel Graphics** | **Windows Terminal** | Windows | `--sixel` で対応 |
| | **VS Code 統合ターミナル** | Windows, Linux, macOS | Sixel 自動検出 (xterm.js) |
| | **WezTerm** | Windows, Linux, macOS | Kitty / Sixel 両対応 |
| | **Foot** | Linux (Wayland) | Kitty / Sixel 両対応 |
| | **iTerm2** | macOS | Sixel 24-bit TrueColor フル対応 |
| | **mlterm** | Linux, Windows, macOS | Sixel リファレンスターミナル |
| | **RLogin** | Windows | 日本で広く使われている Sixel 対応 SSH クライアント |
| | **Alacritty** (Sixelパッチ版) / **xterm** | Linux, macOS | `xterm -ti vt340` モード |

> 各端末における Kitty `t=s` SHM・`f=101` JPEG・SGR-Pixels `1016h`・OSC 22/52/2・CSI u の対応状況と推奨 `config.toml` プリセットは **[端末互換性マトリクス (`docs/guides/terminal-matrix.md`)](docs/guides/terminal-matrix.md)** を参照してください。

### サーバー / 実行環境
- Linux (x86_64, aarch64 / ARM64)
- Rust ツールチェーン (1.70 以上)
- 必要なシステムライブラリ:

```bash
# Ubuntu / Debian (x86_64 / aarch64 ネイティブ環境)
sudo apt-get install -y build-essential pkg-config libpixman-1-dev libxkbcommon-dev libwayland-dev xwayland dbus-daemon

# gparted 等の管理者権限 GUI ツール（Polkit 認証ダイアログ）を使用する場合（いずれか1つ）
sudo apt-get install -y policykit-1-gnome   # Ubuntu 標準の GNOME 認証ダイアログ（推奨）
# または
sudo apt-get install -y lxpolkit           # 軽量な認証ダイアログ
```

---

## インストールとビルド

### ネイティブビルド (x86_64 または aarch64)

```bash
# リポジトリのクローン
git clone https://github.com/totatake/termway.git
cd termway

# リリースビルド (SIMD 高速化 zlib-ng エンジンがデフォルト有効)
cargo build --release
```

バイナリは `target/release/termway` に生成されます。

> **ビルド機能（Features）**:
> - `zlib-ng`（デフォルト有効）: Level 2 最適化（動的ハフマン木＋AVX-512 / AVX2 / ARM NEON ベクトル探索）を適用した SIMD 高速化 zlib エンジン（`flate2`/`zlib-rs`）を使用します。miniz_oxide を上回る高圧縮率（転送サイズ約 10% 削減）と 2,300MB/s 超の高速スループットを両立し、全端末（Noctty, Ghostty, WezTerm, Kitty, Foot, Windows Terminal）で安定動作します。
> - 依存クレート数を最小限に抑えた純粋な `miniz_oxide` 実装でビルドする場合は、`--no-default-features` を指定します:
>   ```bash
>   cargo build --release --no-default-features
>   ```

### aarch64 (ARM64) 向けクロスビルド (Ubuntu x86_64 環境)

Ubuntu x86_64 ホスト上で ARM NEON SIMD 最適化を含む aarch64 バイナリをクロスコンパイルする場合:

```bash
# クロスコンパイルツールチェインと arm64 マルチアーキテクチャ依存関係のセットアップ
sudo ./scripts/setup_cross_aarch64.sh

# Rust の aarch64 ターゲットを追加
rustup target add aarch64-unknown-linux-gnu

# リリースビルド
PKG_CONFIG_ALLOW_CROSS=1 PKG_CONFIG_PATH=/usr/lib/aarch64-linux-gnu/pkgconfig \
  cargo build --release --target aarch64-unknown-linux-gnu
```

バイナリは `target/aarch64-unknown-linux-gnu/release/termway` に生成されます。

### ディストロ配布パッケージ ＆ musl スタティックビルド

- **自己完結 `x86_64-unknown-linux-musl` バイナリ**: Alpine の `pixman-static` + `libxkbcommon-static` を静的リンクした musl バイナリを `./scripts/build_musl_static.sh`（[`packaging/musl/Dockerfile`](packaging/musl/Dockerfile)）で生成できます。
- **Debian / Ubuntu (`.deb`)**: `./scripts/package_deb.sh target/release/termway v0.32.0 amd64 dist/` で `.deb` パッケージを生成できます（GitHub Releases でも配布）。
- **Fedora / RHEL (`.rpm`) ・ Arch Linux (AUR)**: [`packaging/rpm/termway.spec`](packaging/rpm/termway.spec) および [`packaging/aur/PKGBUILD`](packaging/aur/PKGBUILD) を収録しています（詳細は [`packaging/README.md`](packaging/README.md)）。

---

## 使い方

以下の手順では、ビルド済みバイナリ `./target/release/termway`（または `PATH` に通した `termway`）を実行する例を記載しています。

### 1. 内蔵デモGUIの起動
```bash
./target/release/termway --demo
```
Sixelを使いたい場合は `--sixel` を追加します：
```bash
./target/release/termway --sixel --demo
```

### 2. 任意のアプリケーションの実行
`--` の後に実行したいコマンドと引数を指定します（デフォルトで Wayland コンポジタが立ち上がり、組み込みウィンドウマネージャおよび XWayland により Wayland/X11 アプリがそのまま快適に動作します）：

```bash
# GUI アプリケーションを起動（Wayland コンポジタ + Kitty/Sixel 自動検出 + 組み込み WM）
./target/release/termway -- gvim

# Webブラウザを起動（Ubuntu 標準の Snap 版 Firefox にも完全対応）
./target/release/termway -- firefox

# gnome-terminal (D-Bus セッション分離により Termway 内で確実に起動)
./target/release/termway -- gnome-terminal

# 管理者権限 GUI ツール（Polkit 認証ダイアログがターミナル内に表示されます）
./target/release/termway -- gparted

# X11 アプリケーションも内蔵 XWayland 経由でそのまま実行可能
./target/release/termway -- xclock
```

> **Note**:
> - `gvim` や `gedit` 等の自動的にバックグラウンド化（fork）するアプリケーションも、`-f` などのオプション不要でそのまま起動できます。ウィンドウが開いている間セッションを維持し、全ウィンドウを閉じた際に自動で終了します。
> - `firefox` 等のモダンブラウザ（Ubuntu 標準の Snap パッケージを含む）も、systemd ユーザーセッションバスの自動ルーティングにより設定不要でそのまま動作します。
> - 起動したアプリからさらに開かれるブラウザ（VS Code の GitHub ログインで `xdg-open` 経由で開かれる認証ページ等）も Termway 内に表示されます。`PATH` 経由で呼ばれる Snap アプリと URL ランチャーをシムでラップし、ホストのセッションバスへ振り向けています。
> - VS Code や Chromium など、libsecret 経由で OS キーリングに認証情報を保存するアプリも、ホストのキーリングを利用できます。Termway がホストのセッションバスの `org.freedesktop.secrets` を隔離バスへ中継しています。ホストのキーリングがロックされている場合、ロック解除のプロンプトはホスト側の画面に表示されます。
> - `gnome-terminal` などの Single-Instance デーモン機構を持つアプリも、内蔵の独立 D-Bus セッションバスによりリモート画面に飛ぶことなく Termway 内で正常に起動します。
> - `gparted` や `pkexec` 等の管理者権限ツールは、システムに `policykit-1-gnome` または `lxpolkit` 等の認証エージェントが導入されていれば、Termway 画面内にパスワード入力ダイアログが表示されてスムーズに認証・実行できます。
> - X11 アプリケーション実行時は `/tmp/.X11-unix` への書き込み権限が必要です。WSL2（WSLg）やコンテナ等の環境で読み取り専用になっている場合、ホスト環境のディスプレイへ予期せずエスケープすることなく、事前チェックにより安全かつ明確なエラーメッセージを出力して終了します（WSL2 でのエラー時は [FAQ](#よくある質問-faq) を参照し `sudo mount -o remount,rw /tmp/.X11-unix` を実行してください）。
> - **クリップボードの動作**: 双方向クリップボード同期に完全対応しています。アプリ内での `Ctrl-C`（またはマウス選択・右クリックコピー）によるコピーは OSC 52 シーケンスを通じてホスト側（Windows/macOS等）のクリップボードへ即座に同期され、ホスト側からの `Ctrl-V`（または端末の `Ctrl+Shift+V` / 右クリック貼り付け）は Bracketed Paste を通じて日本語やマルチバイト文字を含むテキストをそのままスムーズに貼り付けることができます。
> - **ショートカットキー**: `Ctrl-Q` でいつでも安全に終了できます。また、`F12` キーを押すと現在の GUI 画面を即座に PNG 画像として保存（ワンキースクリーンショット）できます。

### 3. グラフィックスプロトコルの自動検出と明示指定 (`--kitty`, `--sixel`)

termway は起動時に端末エミュレータのプロトコル対応状況を自動検出します：
- **Kitty 対応端末**（Noctty, Kitty, Ghostty, WezTerm 等）: 自動的に Kitty Graphics Protocol を使用
- **Sixel 対応端末**（Windows Terminal, VS Code 統合ターミナル, iTerm2, Foot, mlterm, RLogin 等）: 自動的に Sixel プロトコルを使用
- **VTE 系端末**（GNOME Terminal, xterm 等）: 自動的に Sixel プロトコルへフォールバック

明示的にプロトコルを強制したい場合は `--kitty` または `--sixel`、あるいは環境変数 `TERMWAY_FORCE_PROTOCOL`（`TERMWAY_FORCE_PROTOCOL=sixel|kitty`）を指定できます：

```bash
# Sixel プロトコルを明示指定
./target/release/termway --sixel -- gvim

# Kitty プロトコルを明示指定
./target/release/termway --kitty -- gvim

# 環境変数で指定（スクリプトやリモートセッションで便利）
TERMWAY_FORCE_PROTOCOL=sixel ./target/release/termway -- gvim
```

#### Kitty Graphics Protocol `f=101` (JPEG) 拡張と動的フォールバック
専用に拡張された Noctty（※本家 upstream には未マージの独自拡張版）などの対応端末向けに、純粋 Rust 製ゼロアロケーション Baseline JPEG エンコーダによる Kitty `f=101` 拡張ストリーミングに対応しています。動画フレームや高エントロピー画面の PTY 転送帯域を従来の zlib 比でさらに約 80% 削減します。未対応の端末（公式の Noctty、Kitty 本家、Ghostty 本家、WezTerm 等）では起動時のプローブ検知により安全に `f=32,o=z`（zlib）へ自動フォールバックします。

> [!IMPORTANT]
> **端末側の独自拡張と安定性に関する注意点 (Noctty / Ghostty)**
> 1. **Kitty JPEG モード (`f=101`) の利用要件**:
>    `f=101` による JPEG ストリーミングを利用するには、**専用に Kitty Graphics Protocol を拡張した Noctty（本家 upstream に未マージの実験的ブランチ/フォーク）が必要**です。公式リリースの Noctty や Ghostty、Kitty 本家では `f=101` が未サポートのため、termway は自動プローブにより安全に標準の `f=32,o=z`（zlib 圧縮）へフォールバックして動作します。
> 2. **Noctty / Ghostty での動画再生時クラッシュ問題と修正状況**:
>    以前のバージョンの Noctty や Ghostty では、動画再生（YouTube 等）のような高負荷・高スループットな画像転送を連続して行うと、内部テクスチャ管理や描画キューの競合により**端末エミュレータ自体が突然クラッシュ（SIGSEGV / 異常終了）する課題**が存在していました。**Noctty ではバージョン 1.3.136 にてこの問題が修正済み**となっており、長時間の高フレームレート動画ストリーミングも安定して動作します。Noctty 利用時はバージョン 1.3.136 以降へのアップデートを推奨します（※Ghostty 等の未修正端末では引き続き高負荷時のクラッシュにご注意ください）。

- CLI オプション:
  - `--jpeg`: Kitty `f=101` JPEG 拡張を強制有効化（非対応端末では画面が乱れる可能性があるため通常は自動検知を推奨）
  - `--no-jpeg`: JPEG 拡張を無効化（標準の zlib `f=32,o=z` を強制）
  - `--jpeg-quality <1-100>`: JPEG 圧縮品質を指定（デフォルト: `75`）
- 環境変数:
  - `TERMWAY_KITTY_JPEG=1` / `true`（強制有効）、`0` / `false`（強制無効）、未設定 / `auto`（自動プローブ判定）
  - `TERMWAY_JPEG_QUALITY=1..=100`（品質指定）
  - `TERMWAY_JPEG_SIMD=0`（AVX2/NEON SIMD を無効化し純粋スカラーにフォールバック）
  - `TERMWAY_PIPELINE=serial`（ダブルバッファリングパイプラインを無効化し直列実行）
  - `TERMWAY_RENDER=full`（変化した領域だけでなく、毎フレーム画面全体を描画・走査）

```bash
# JPEG 拡張を明示的に有効化して動画アプリやブラウザを起動
./target/release/termway --jpeg -- firefox
```

### 4. フォントセルサイズの動的測定と補正 (`--cell-size`, `TERMWAY_CELL_SIZE`)

Sixel および SGR マウスプロトコルでのピクセルパーフェクトな追従のため、起動時に `\x1b[16t` (Report font cell size) および `\x1b[14t` (Report text area size) を自動送信してターミナルの物理セル寸法を問い合わせます。
端末エミュレータ（VTE/GNOME Terminal等）がこれらに応答しない場合、以下の方法でセルサイズを明示的に指定・調整できます：

- CLI オプション: `--cell-size <幅x高さ>` (例: `--cell-size 10x22`)
- 環境変数: `TERMWAY_CELL_SIZE=<幅x高さ>` (例: `export TERMWAY_CELL_SIZE=10x22`)

```bash
# セルサイズを指定して起動
./target/release/termway --cell-size 10x22 -- gvim

# または環境変数で指定
export TERMWAY_CELL_SIZE=10x22
./target/release/termway -- gvim
```

### 5. 性能プロファイリングと JSON 出力 (`--profile`, `TERMWAY_PROFILE_FILE`)

パイプライン各段（Pixman レンダリング、Damage 差分走査、Kitty/Sixel プロトコルエンコード、PTY 端末書き込み）の平均/最大レイテンシや転送スループットを計測・可視化できます：

- **CLI オプション**: `--profile`
- **環境変数**:
  - `TERMWAY_PROFILE=1`: `--profile` フラグと同様にプロファイラを有効化
  - `TERMWAY_PROFILE_FILE=<ファイルパス>`: 終了時に指定したファイルパスへ JSON 形式で性能レポートを保存

アプリケーション終了時（`Ctrl-Q` 等）に、標準エラー出力（stderr）に整形されたサマリーを出力し、`TERMWAY_PROFILE_FILE` が設定されている場合は JSON ファイルを自動生成します：

```bash
# JSON 形式のレポート出力を指定して実行
TERMWAY_PROFILE_FILE=/tmp/profile.json ./target/release/termway --profile -- firefox
```

出力される JSON の形式：
```json
{
  "duration_sec": 12.345,
  "render_frames": 136,
  "clean_skips": 12,
  "jobs_submitted": 136,
  "jobs_rendered": 136,
  "partial_frames": 45,
  "frames_dropped": 0,
  "avg_render_ms": 1.250,
  "max_render_ms": 3.400,
  "avg_damage_us": 45.200,
  "max_damage_us": 120.000,
  "avg_encode_ms": 2.100,
  "max_encode_ms": 4.500,
  "avg_write_ms": 0.850,
  "max_write_ms": 2.100,
  "total_bytes": 1258291,
  "kb_per_sec": 99.55,
  "trace_file": "/tmp/termway_trace.json"
}
```

### 6. タイムライン・トレーシングと Perfetto 可視化 (`--trace`, `TERMWAY_TRACE_FILE`)

ナノ〜マイクロ秒単位のパイプライン挙動やフレームドロップ原因の特定のため、ゼロアロケーション（ホットパスでのヒープ確保 0 回）のタイムライントレーサーを内蔵しています。イベントはスレッド毎の固定長リングバッファ（1 イベント 32 バイト固定）に記録され、終了時やシグナル受信時に Perfetto（[ui.perfetto.dev](https://ui.perfetto.dev)）で開ける Chrome Trace Event JSON として出力されます。

- **CLI オプション**:
  - `--trace`: タイムライントレースを有効化（Chrome Trace Event 形式）。
  - `--trace-file <PATH>`: トレース JSON の出力先（`.gz` 指定時は自動 gzip 圧縮。未指定時は `/tmp/termway_trace.json`）。
  - `--trace-buffer <N>`: スレッド毎のリングバッファ容量（例: `64k`, `256k`, `1m`。デフォルト: `65536`）。
  - `--trace-flush-secs <N>`: N 秒毎にトレーススナップショットを連番ファイル（例: `/tmp/termway_trace.1.json`）へローテート保存。
  - `--trace-no-input`: 高頻度なマウス移動でリングが溢れるのを防ぐため、入力系イベントの記録を無効化。
- **環境変数**:
  - `TERMWAY_TRACE=1`: トレース有効化（`--trace` と等価）。
  - `TERMWAY_TRACE_FILE=<PATH>`: 出力先パス（指定時は暗黙にトレース有効化）。
  - `TERMWAY_TRACE_BUFFER=64k`: リング容量。
  - `TERMWAY_TRACE_FLUSH_SECS=10`: 定期スナップショット間隔（秒）。
  - `TERMWAY_TRACE_NO_INPUT=1`: 入力イベント記録を抑制。

```bash
# 集計サマリーとタイムラインを同時採取
TERMWAY_PROFILE_FILE=/tmp/profile.json \
TERMWAY_TRACE_FILE=/tmp/termway_trace.json.gz \
  ./target/release/termway --profile --trace -- firefox

# ブラウザで https://ui.perfetto.dev を開き、/tmp/termway_trace.json.gz をドラッグ＆ドロップ
# - frame_id による Render -> EnqueueSubmit -> BackendEncode -> BackendWrite の矢印 flow を追跡
# - ウィンドウ状態遷移カウンタトラック (win_{id}_state: 0=最小化, 1=フローティング, 2=最大化)
# - PTY 送信キュー滞留バイト数 (TIOCOUTQ) とインプレース共結成された高頻度マウス移動
```

**リアルタイム・事後解析スナップショット**:
- `SIGUSR1` または `SIGUSR2` 送信時（`kill -USR1 $(pgrep termway)`）に、その時点の連番スナップショット（`/tmp/termway_trace.1.json` 等）を出力。
- 万が一の panic 発生時にも、端末安全復元フックが端末を正常状態に戻した直後にトレースバッファを自動ダンプ。
- `--hud` と `--trace` を併用すると、HUD 上にリング溢れ件数 `Ovf` がリアルタイム表示されます。

### 7. ショートカットキーと便利機能

| キー操作 | 機能 | 説明 |
| :--- | :--- | :--- |
| `Ctrl-Q` | 安全終了 (Exit) | アプリケーションを終了し、ターミナルの生モードと画面状態を正常に復元します |
| `F12` | ワンキースクリーンショット | 現在の GUI 画面を即座に PNG 画像として保存します（`TERMWAY_SCREENSHOT_DIR` で保存先指定可、デフォルト: カレントディレクトリ） |
| `Ctrl-C` / マウス選択 | クリップボードへコピー | アプリ内の選択テキストを OSC 52 経由でホスト OS（Windows / macOS等）のクリップボードへ同期します |
| `Ctrl-V` / 端末貼り付け | クリップボードから貼り付け | ホスト側でコピーしたテキストを Bracketed Paste 経由で日本語・マルチバイト文字も含めそのままアプリへ貼り付けます |
| マウス中クリック | Primary Selection 貼り付け | テキスト選択範囲を Wayland Primary Selection プロトコル（`zwp_primary_selection_v1`）経由で貼り付けます |

### 8. 主なコマンドラインオプション

| オプション | 引数 | 説明 | デフォルト |
| :--- | :--- | :--- | :--- |
| `--config` | `<PATH>` | TOML 設定ファイルを読込（`TERMWAY_CONFIG` も可。優先順位: CLI > Env > File） | `~/.config/termway/config.toml` |
| `--kitty` | - | Kitty Graphics Protocol を明示的に使用する | 自動検出 |
| `--sixel` | - | Sixel Graphics Protocol を明示的に使用する | 自動検出 |
| `--jpeg` | - | Kitty Graphics Protocol JPEG 拡張 (`f=101`) を明示的に有効化 | 自動プローブ判定 |
| `--no-jpeg` | - | Kitty Graphics Protocol JPEG 拡張を無効化（標準 zlib `f=32,o=z` を強制） | 自動プローブ判定 |
| `--jpeg-quality` | `<1-100>` | JPEG 圧縮品質 (1〜100) を設定 | `75` |
| `--jpeg-subsampling` | `<MODE>` | JPEG サブサンプリング（`4:4:4`, `4:2:2`, `4:2:0`, `auto`。`TERMWAY_JPEG_SUBSAMPLING` でも可） | `4:2:0` |
| `--sixel-palette` | `<MODE>` | Sixel パレット方式（`rgb332` または `adaptive`。`TERMWAY_SIXEL_PALETTE` でも可） | `rgb332` |
| `--shm` / `--no-shm` | - | ローカル Kitty POSIX 共有メモリ転送（`t=s`）の強制有効化 / 無効化（`TERMWAY_KITTY_SHM` でも可） | ローカル自動検出 / SSH 時は無効 |
| `--no-compress` | - | Kitty PTY で無圧縮生 RGBA（`f=32`）を転送（`TERMWAY_NO_COMPRESS=1` でも可） | 無効 |
| `--pixel-mouse` | - | SGR-Pixels (DEC 1016h) 1px 精度マウストラッキングを明示的に有効化 | 自動検出 |
| `--no-pixel-mouse` | - | SGR-Pixels を無効化（標準セル単位モードを強制） | 自動検出 |
| `--no-host-keyring` | - | ホストの `org.freedesktop.secrets` キーリング中継およびホスト Ambient D-Bus / Snap ランチャーシムのルーティングを無効化（`TERMWAY_NO_HOST_KEYRING=1` でも可） | 有効（Allow-list制限あり） |
| `--no-osc52` | - | OSC 52 によるホストクリップボード同期を無効化（`TERMWAY_NO_OSC52=1` でも可） | 有効 |
| `--no-wm` | - | 内蔵ウィンドウマネージャを無効化（装飾・タスクバーなし。`sway` 等のネストコンポジタ向けに全画面配置し、Kitty モード時は最下行も画像描画に使用） | 有効 |
| `--transparent` / `--no-transparent` | - | ウィンドウのアルファ値を Kitty へ渡し、ウィンドウが透明な部分（例: `background-color: rgba(...)` の GTK テーマ）に端末の背景を表示。Kitty のみ：部分オーバーレイと JPEG を無効化。PTY 転送では変化に触れた 16x4 セルのタイルだけを再送し、SHM 転送やセルグリッドに整列しないフレームでは全画面を再送。Sixel では無視 | 無効 |
| `--no-polkit` | - | Polkit 認証エージェントの自動起動を無効化（`TERMWAY_NO_POLKIT=1` でも可） | 有効 |
| `--cell-size` | `<WxH>` | フォントセル寸法（幅x高さ）をピクセル単位で明示指定 (例: `10x22`) | SGR 14t 自動測定 |
| `--width` | `<PIXELS>` | 仮想ディスプレイ解像度の幅 (`320..=7680`) | 端末サイズから自動算出 |
| `--height` | `<PIXELS>` | 仮想ディスプレイ解像度の高さ (`240..=4320`) | 端末サイズから自動算出 |
| `--virtual-size` | `<WxH>` | 画面パン用の大解像度仮想デスクトップ指定 (例: `1920x1080`、`TERMWAY_VIRTUAL_SIZE` も可) | 自動（ビューポートと同一） |
| `--fps` | `<FPS>` | 目標フレームレート | `30` |
| `--scale` | `<FACTOR>` | Wayland 出力スケール係数 (HiDPI / Fractional Scale 制御, 例: `1.25`, `1.5`, `2.0`) | `1.0` |
| `--hud` | - | 画面上部にリアルタイムパフォーマンスインジケータ（FPS・エンコード時間・帯域・Damageタイル数・トレースリング溢れ `Ovf`）を表示 | 無効 |
| `--adaptive` | - | 適応制御ループ（FPS・JPEG 品質・部分矩形閾値の動的調整）を有効化（`TERMWAY_ADAPTIVE=1` でも可） | 無効 |
| `--profile` | - | 終了時にパイプライン各段（描画・差分検出・エンコード・端末書込）のレイテンシと帯域統計を stderr に表示（`TERMWAY_PROFILE=1` でも有効化可。`TERMWAY_PROFILE_FILE=<PATH>` で JSON 出力可） | 無効 |
| `--gpu` / `--no-gpu` | - | 実験的ランタイム EGL/GBM + `zwp_linux_dmabuf_v1` リードバックの有効/無効（`TERMWAY_GPU=1` でも可） | 無効（CPU Pixman） |
| `--gpu-device` | `<PATH>` | `--gpu` 使用時の DRM レンダーノード指定（例: `/dev/dri/renderD128`、`TERMWAY_GPU_DEVICE` も可） | 自動検出 |
| `--trace` | - | ゼロアロケーション・タイムライントレースを有効化（Perfetto 互換 Chrome Trace Event JSON） | 無効 |
| `--trace-file` | `<PATH>` | トレース出力先パス（`.gz` 指定時は自動圧縮。未指定時は `/tmp/termway_trace.json`） | `/tmp/termway_trace.json` |
| `--trace-buffer` | `<N>` | スレッド毎のトレースリング容量（例: `64k`, `256k`, `1m`） | `65536` |
| `--trace-flush-secs` | `<N>` | N 秒毎に連番スナップショットを出力・ローテーション | `0` (無効) |
| `--trace-no-input` | - | 高頻度マウス移動からリングを守るため入力系イベントの記録を無効化 | 無効 |
| `--no-splash` | - | 起動時のアニメーションスプラッシュ画面を非表示にする | 無効 |
| `--demo` | - | 内蔵 GTK3 デモアプリを起動 | - |
| `--query` | - | 端末の機能診断レポート（解像度・グラフィックス・マウス・XWayland等）を表示して終了 | - |
| `-V`, `--version` | - | バージョン情報を表示 | - |
| `-h`, `--help` | - | ヘルプ情報を表示 | - |

---

## よくある質問 (FAQ)

### Q. WSL2 (Ubuntu) 環境で `/tmp/.X11-unix` の書き込みエラーが出る / X11 アプリが起動しない
**A.** WSL2（WSLg 有効環境）では、ホスト側（Windows/WSLg）の X11 ソケットを共有するため、`/tmp/.X11-unix` が読み取り専用（`ro`）でマウントされている場合があります。`termway` 内蔵の XWayland が独立した X11 ディスプレイソケット（`:10` 以降）を作成できるようにするため、以下のコマンドで `/tmp/.X11-unix` を読み書き可能（`rw`）に再マウントしてください：

```bash
sudo mount -o remount,rw /tmp/.X11-unix
```

WSL2 起動時に自動で再マウントしたい場合は、`/etc/wsl.conf` に以下を追記して設定を永続化できます：

```ini
# /etc/wsl.conf
[boot]
command = "mount -o remount,rw /tmp/.X11-unix"
```

---

## テスト実行

本プロジェクトは要求仕様からシステム受入テストまでの厳密なトレーサビリティを確保して開発されており、単体テスト・結合テスト・ベンチマークテスト・E2Eシステムテストが整備されています。

```bash
# 全テスト (単体・結合・ベンチマーク・E2E: 計283テスト + 無視指定のエンコーダベンチマーク 1 件) の実行
cargo test --release
```

---

## 開発背景とユースケース

### なぜターミナル内にGUIを表示するのか？
従来のリモートGUIアプローチ（X11 Forwarding や VNC/RDP、Webベースなど）は、クライアント側に専用ソフト（Xサーバー、VNC Viewer等）を要求し、専用ポートの開放やポートフォワーディングを必要とします。

`termway` は、**「すべての画面描画と入力を、純粋な標準入出力（TTY/PTY のテキストストリーム）の中にカプセル化する」** という設計思想を持ちます。

1. **踏み台（Bastion）や超高セキュリティ環境での突破力**:
   - `AllowTcpForwarding no`（SSHポートフォワード禁止）やファイアウォールでポートが塞がれているクラウドやエンタープライズ環境でも、**SSH の単一ポート（PTY 1本）さえ通れば 100% GUI が動作**します。
2. **tmux による「GUI セッションの完全永続化」**:
   - 通常の X11/Wayland アプリは接続が切れると終了しますが、`termway` を tmux 内で起動しておけば、回線が切断されても後から `tmux attach` することで**作業中の GUI 状態へ即座に復帰**できます。
3. **クライアント環境のポータビリティ**:
   - 手元のマシンに X サーバーや専用ランタイムをインストールする必要がなく、iPad のターミナルや会社支給の制限端末からでも Linux GUI ツールを利用可能です。

### 手法別の比較

| 項目 | termway (In-Terminal GUI) | SSH X11 Forwarding (`ssh -X`) | リモートデスクトップ (VNC / RDP) |
| :--- | :--- | :--- | :--- |
| **クライアント要件** | **対応ターミナルのみ (Kitty, WinTerm等)** | Xサーバー (XQuartz, VcXsrv等) | 専用 Viewer (TightVNC, mstsc等) |
| **使用ポート** | **SSH (22) のみ** | SSH (22) のポート転送 | 専用ポート (5900, 3389等) |
| **ファイアウォール耐性**| **極めて高い (PTY が通れば動作)** | 中 (ポートフォワード許可が必要) | 低 (専用ポート開放が必要) |
| **セッション永続性 (tmux)**| **完全対応 (デタッチ・再アタッチ可)** | 不可 (SSH切断で全滅) | サーバー側で維持可能 |

---

## ドキュメント

設計・仕様・運用ガイドの詳細は [`docs/`](docs/README.md) に整理しています：

- **[概要・開発背景と比較 (`docs/overview.md`)](docs/overview.md)**: なぜ端末内 GUI か、SSH X11 / VNC / RDP との比較、実践ユースケース。
- **[システムアーキテクチャ詳細設計書 (`docs/architecture.md`)](docs/architecture.md)**: 静的構造（レイヤー構成・クラス図・責務分割）および動的構造（起動シーケンス・非同期レンダリングパイプライン・ウィンドウ状態遷移・ヒットテスト優先順位）。
- **[要求仕様書 (`docs/requirements.md`)](docs/requirements.md) ・ [テスト仕様 (`docs/testing.md`)](docs/testing.md)**: 機能・非機能要件、トレーサビリティマトリクス、テストスイート一覧（最新実行ログは [test-results.md](docs/reports/test-results.md)）。
- **[利用ガイド (`docs/guides/usage.md`)](docs/guides/usage.md)**: 対応端末、CLI オプション、`TERMWAY_*` 環境変数、ショートカット、トラブルシューティング。
- **[端末互換性マトリクス (`docs/guides/terminal-matrix.md`)](docs/guides/terminal-matrix.md)**: 主要端末別のプロトコル・マウス精度・OSC 対応一覧と推奨設定。
- **[Architecture Decision Records (`docs/adr/`)](docs/adr/README.md)**: 設計上の意思決定とトレードオフの記録（[ADR-0001: ハイブリッド D-Bus セッションルーティング](docs/adr/0001-hybrid-dbus-session-routing.md), [ADR-0003: ゼロアロケーション・タイムライントレーサー](docs/adr/0003-zero-allocation-time-line-tracer.md) 等）。
- **[サブシステム設計パック (`docs/design/`)](docs/design/README.md)**: [非同期パイプライン＆SIMD JPEG (`docs/design/pipeline/`)](docs/design/pipeline/README.md) と [タイムライン・トレーシング (`docs/design/trace/`)](docs/design/trace/README.md) の詳細設計。
- **[計測・検証レポート (`docs/reports/`)](docs/reports/README.md)**: パイプライン最適化ベンチマークおよびテスト実行結果スナップショット。
- **[エンジニアリング・ロードマップ (`docs/roadmap.md`)](docs/roadmap.md)**: パフォーマンス刷新・ドメイン分割・エンジン統合の達成状況と今後の計画。

---

## コントリビュート・セキュリティ

コントリビューションを歓迎します。Linux ビルドの前提パッケージ・テストコマンド・ホットパス不変条件は [CONTRIBUTING.md](CONTRIBUTING.md)、更新履歴は [CHANGELOG.md](CHANGELOG.md)、脆弱性の非公開報告手順は [SECURITY.md](SECURITY.md) をご覧ください。

---

## ライセンス

本プロジェクトは [MIT License](LICENSE) の下で公開されています。

