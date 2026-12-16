# termway システムアーキテクチャ詳細設計書 (v0.31.0)

本書は、`termway` の**静的構造（モジュール構成・クラス/構造体関係・責務分割）**および**動的構造（起動シーケンス・非同期レンダリングパイプライン・ウィンドウ状態遷移・入力ディスパッチ）**について解説する技術設計ドキュメントです。

---

## 1. 静的構造 (Static Architecture)

### 1.1 レイヤー構成とディレクトリツリー

`termway` は単一バイナリの Smithay ベース自立型 Wayland コンポジタとして設計されており、以下の疎結合なコアレイヤーで構成されています（v0.6.0 にて Smithay + XWayland へ一本化、v0.7.0〜v0.19.0 にてモジュール分割・SIMD・Kitty/Sixel 最適化・Fractional Scale・`f=101` JPEG・SGR-Pixels・ゼロアロケーショントレーサ・Wayland ポインタフレーム分離を段階導入し、v0.20.0 にて Double-Buffering 非同期パイプライン＋AVX2/NEON SIMD JPEG＋`writev` ゼロコピー送信を統合、v0.21.0 にて 8 方向リサイズとパーシャル画面外ドラッグを実装、v0.22.0 にて VS Code 端末向け Sixel 優先選択と `--wayland` オプション廃止を実施、v0.23.0 にて Secret Service / OSC 52 / `XDG_RUNTIME_DIR` のセキュリティ強化を実施、v0.24.0 にて OSS リポジトリ構造およびドキュメント体系を標準化し、v0.25.0 にて Kitty 最大 8 個の互いに素な部分オーバーレイ（ADR-0006）・`--no-wm` モード・`Alt`/`Super` 修飾キー対応・Zellij/ネスト実行/端末切断時の堅牢化を統合、v0.26.0 にて CI 品質ゲート・aarch64 QEMU SIMD テスト拡充・`fuzz/` パーサファジング・`nix` 移行・ADR-0007 採択・軽量 Wayland 相互運用プロトコル `wp_cursor_shape_v1` / `xdg_output_v1` / `xdg_activation_v1` / SHM `ABGR8888` を導入、v0.26.1 にて XWayland `XSetInputFocus` / `WM_TAKE_FOCUS` 同期・OR ポップアップフォーカス保持および優雅な `[×]` 終了・`SIGTERM` グレース処理を修正、v0.26.2 にて `extract_mcu_neon` の 4:2:0 クロマ間引き INV-4 ビット完全一致修正・Rust 1.100 Clippy (`as_chunks`) ＆ `aarch64` Clippy 解消・`security-audit` CI 権限付与を実施、v0.27.0 にて `wp_presentation` プレゼン同期・`--adaptive` 適応制御ループ（`adaptive.rs`）・ローカル Kitty POSIX 共有メモリ転送 `t=s` ＆ 無圧縮 `f=32`・JPEG `4:4:4`/`4:2:2`/`auto` サブサンプリング（INV-4 SIMD）・Sixel Median-Cut 256 色パレット最適化・XWayland `XI_DeviceChanged` 連鎖回避による X11 版 Chrome ホイールスクロール修正・`--no-wm` 時 `has_ssd` 整合を実施、v0.28.0 にて `config.toml` 設定ファイル・`CLI > Env > File > Default` 優先順位階層（ADR-0008 / `config.rs`）・`--virtual-size` 仮想画面パン＆ビューポート描画／タスクバー操作・`zwp_text_input_v3` IME Preedit HUD・`zwp_pointer_constraints_v1` / `zwp_relative_pointer_v1` ポインタキャプチャを導入、v0.29.0 にて musl スタティック／ディストロ配布基盤・端末互換マトリクスおよびオプトイン `--gpu` による実行時 `dlopen` EGL/GBM＋`zwp_linux_dmabuf_v1` リードバックを導入、v0.29.1 にて `XTVERSION`/Secondary DA 判定による WezTerm 向け Kitty 配置 ID (`p=1`) 自動省略を実施、v0.30.0 にて `writev_all_cancellable` による `EAGAIN` 上限・書込エラー計上・D-Bus セットアップタイムアウト（フェーズ 40）および不正 UTF-8/CSI/サイズ応答パーサ厳格化・RAII `ProbeTermGuard` ＋ `XTVERSION` SSH Kitty 自動信頼統合（フェーズ 41）を導入、v0.31.0 にて `--transparent` / `--no-transparent` 透過ウィンドウ背景と 16x4 セル整列タイル差分転送（ADR-0009 / ADR-0010）、Perfetto 1-based `tid` 分離と `DamageScan` 実ピクセル記録、および `/tmp/.X11-unix` `0o1777` 自動作成・`is_snap_command` ELF 除外/4KB 上限・`--no-default-features` RFC 1952 GZIP 出力・`kitty_placement_id` `config.toml` 統合・`surface_for_x11` 多ウィンドウ整合（フェーズ 42）を導入）。

```text
src/
├── main.rs                         # CLIパーサー、グラフィックスプロトコル自動判定、エントリポイント
├── lib.rs                          # クレート公開モジュール定義
├── config.rs                       # 純粋 Rust TOML サブセットパーサ・CLI > Env > File 優先順位リゾルバ・--query 設定ダンプ
├── error.rs                        # 統一エラー列挙型 (TermwayError)
├── backend/                        # 【描画バックエンド・非同期I/O層】
│   ├── mod.rs
│   ├── terminal.rs                 # TerminalBackend: Double-Buffering 非同期 Encode / Write パイプライン
│   └── vectored.rs                 # writev_all: scatter-gather ゼロコピー PTY 出力
├── compositor/                     # 【Smithay Wayland コンポジタ & WM コア層】
│   ├── mod.rs                      # TermwayCompositor: 統一 FD ポーリング、フレームペーシング、メインループ
│   ├── adaptive.rs                 # AdaptiveController: TIOCOUTQ・p99 遅延に基づく適応 FPS / JPEG 品質 / 部分転送閾値制御
│   ├── env.rs                      # XDG ランタイム環境設定、X11 ディスプレイ候補検索、シグナル処理、ログ出力
│   ├── gpu.rs                      # GpuBackend: 実行時 dlopen による EGL/GBM 初期化＆dmabuf GPU-to-CPU リードバック（--gpu 時のみ有効）
│   ├── taskbar.rs                  # Taskbar & TaskbarChip: 下部ステータスバー・タスクバーチップ生成とクリック判定
│   ├── profile.rs                  # CompositorMetrics: パイプライン各段レイテンシ集計、帯域測定、レポート出力
│   ├── screenshot.rs               # save_screenshot: フレームバッファからの PNG スクリーンショット出力
│   ├── state.rs                    # TermwayState: コンポジタ全体のオーケストレータ状態 & JSON 状態ダンプ
│   ├── window_manager.rs           # WindowManager: Z-order・フォーカス・ドラッグ・最小化/最大化・リサイズ再配置
│   ├── window.rs                   # ManagedWindow / WindowSurface / WindowDragState: ウィンドウジオメトリ・ヒットテスト
│   ├── handlers/                   # Smithay プロトコルハンドラ群（ドメイン別分割）
│   │   ├── mod.rs                  # delegate_*! マクロ集約 (compositor, xdg_shell, seat, fractional_scale, viewporter)
│   │   ├── compositor.rs           # CompositorHandler / BufferHandler / ShmHandler / DmabufHandler / OutputHandler / FractionalScaleHandler
│   │   ├── xdg_shell.rs            # XdgShellHandler / XdgDecorationHandler (Toplevel・Popup・Configure制御)
│   │   └── seat.rs                 # SeatHandler / SelectionHandler / DataDeviceHandler (OSC 52 & クリップボード統合)
│   ├── xwayland.rs                 # XwmHandler / XWaylandShellHandler: X11 ウィンドウ管理 & Override-Redirect 制御
│   ├── input.rs                    # SGRマウス・ANSIキーイベントの座標変換、WM操作、Smithay Seat ディスパッチ
│   ├── renderer.rs                 # TermwayRenderer: Pixman オフスクリーン合成（パス統合）、ポップアップ・スプラッシュ描画
│   ├── decoration.rs               # Openbox/Fluxbox 風 SSD タイトルバー・ボタン・枠線描画
│   ├── bitmap_font.rs              # ビットマップフォント文字列レンダラ・グラデーション描画
│   └── font_data.rs                # 内蔵 8x8 ASCII ビットマップフォントデータ
├── display/                        # 【フレームバッファ・差分検出層】
│   ├── mod.rs
│   ├── damage.rs                   # DamageTracker: 32x32 タイル FNV-1a ハッシュ比較 (AVX2 SIMD 高速化)
│   └── framebuffer.rs              # Framebuffer: RGBA8888 バッファ & BGRX→RGBA 変換 (AVX2 SIMD 高速化)
├── protocol/                       # 【ターミナルプロトコル エンコード・デコード層】
│   ├── mod.rs
│   ├── jpeg.rs                     # 純粋 Rust Baseline JPEG (YCbCr 4:2:0) エンコーダ
│   ├── jpeg_simd/                  # SIMD JPEG 加速 (x86_64 AVX2 / aarch64 NEON / スカラーフォールバック)
│   │   ├── mod.rs
│   │   ├── avx2.rs
│   │   └── neon.rs
│   ├── kitty.rs                    # KittyEncoder & KittyStreamEncoder: RFC 1950 zlib 圧縮 (o=z) & ゼロアロケーション Base64 ストリーミング
│   ├── sixel.rs                    # SixelEncoder & SixelStreamEncoder: ダーティバンドキャッシュ、RGB332 減色、RLE 圧縮 (AVX2 + tzcnt)
│   ├── sgr_mouse.rs                # SgrMouseParser: xterm SGR 1006 (Any-event 1003h) & SGR-Pixels マウスシーケンスパーサー
│   └── keyboard.rs                 # KeyboardParser: UTF-8・ANSI/CSI 修飾キー・Bracketed Paste パーサー
├── session/                        # 【セッション管理・IPC ブリッジ層】
│   ├── mod.rs                      # SessionManager: ハイブリッド D-Bus 管理、Snap シム生成、Polkit エージェント管理
│   └── secret_bridge.rs            # SecretServiceBridge: org.freedesktop.secrets D-Bus 中継ブリッジ
├── terminal/                       # 【端末制御・RAII 保護・解像度検出層】
│   ├── mod.rs
│   ├── raw.rs                      # RawModeGuard: termios Raw モード & Alternate Screen の RAII 復元保証
│   ├── query.rs                    # GraphicsProtocol: 端末環境変数およびエスケープシーケンス応答によるプロトコル検出
│   ├── sanitize.rs                 # 端末テキストサニタイズ & CJK カラム幅計算
│   └── winsize.rs                  # TerminalSize: TIOCGWINSZ & SGR 14t/16t セルピクセル寸法測定・SIGWINCH 捕捉
└── trace/                          # 【ゼロアロケーション・タイムライントレース層】
    ├── mod.rs                      # トレース初期化、グローバル有効化フラグ、セッション時刻
    ├── event.rs                    # TraceEvent (32B Copy)、Phase、ThreadRole、EventId
    ├── ring.rs                     # ThreadRing (スレッド独立固定長リング、drop-oldest、共結成)
    ├── frame.rs                    # frame_id 採番、パイプライン非同期フロー
    └── writer.rs                   # Chrome Trace Event JSON / .gz 出力、連番スナップショット
```

---

### 1.2 パッケージ・モジュール依存関係図

上位の `TermwayCompositor` が各ドメインモジュールを統括し、下位の `protocol` / `display` / `terminal` は Wayland や Smithay に依存しない独立した純粋モジュールとして単体テスト可能に設計されています。

```mermaid
flowchart TB
    subgraph CLI["エントリポイント (src/main.rs)"]
        Main["main() / CLI Parser"]
    end

    subgraph CompositorLayer["コンポジタコア層 (src/compositor/)"]
        Comp["TermwayCompositor<br/>(mod.rs / env.rs / profile.rs / screenshot.rs)"]
        State["TermwayState<br/>(state.rs)"]
        WM["WindowManager & ManagedWindow<br/>(window_manager.rs / window.rs)"]
        Taskbar["Taskbar & TaskbarChip<br/>(taskbar.rs)"]
        Handlers["Protocol Handlers<br/>(handlers/{compositor,xdg_shell,seat}.rs)"]
        XWL["XWayland & X11Wm Handler<br/>(xwayland.rs)"]
        Input["Input Dispatcher<br/>(input.rs)"]
        Renderer["TermwayRenderer & Decoration<br/>(renderer.rs / decoration.rs / bitmap_font.rs)"]
    end

    subgraph SessionLayer["セッション・IPC層 (src/session/)"]
        Sess["SessionManager<br/>(Isolated & Ambient D-Bus / Polkit)"]
        Secret["SecretServiceBridge<br/>(secret_bridge.rs)"]
    end

    subgraph BackendLayer["描画バックエンド層 (src/backend/)"]
        Backend["TerminalBackend<br/>(Async Worker Thread)"]
    end

    subgraph DisplayLayer["フレームバッファ・差分層 (src/display/)"]
        Damage["DamageTracker<br/>(AVX2 Tile Hash)"]
        FB["Framebuffer<br/>(AVX2 BGRX->RGBA)"]
    end

    subgraph ProtocolLayer["プロトコル変換層 (src/protocol/)"]
        Kitty["KittyEncoder & KittyStreamEncoder<br/>(Zero-Alloc zlib + Base64)"]
        Sixel["SixelEncoder & SixelStreamEncoder<br/>(Dirty Band Cache + AVX2 RGB332 + RLE)"]
        MouseP["SgrMouseParser"]
        KeyP["KeyboardParser"]
    end

    subgraph TerminalLayer["端末制御層 (src/terminal/)"]
        Raw["RawModeGuard"]
        WinSize["TerminalSize & SIGWINCH"]
        Query["GraphicsProtocol Query"]
    end

    Main --> Query
    Main --> Comp
    Comp --> State
    Comp --> Renderer
    Comp --> Backend
    Comp --> Sess
    Comp --> Damage
    Comp --> Input
    Comp --> Taskbar
    Comp --> Raw
    Comp --> WinSize

    State --> WM
    State --> Handlers
    State --> XWL
    Input --> State
    Input --> WM
    Input --> Taskbar
    Input --> MouseP
    Input --> KeyP

    Sess --> Secret
    Backend --> Kitty
    Backend --> Sixel
    Backend --> FB
```

---

### 1.3 コア構造体クラス図 (Class / Ownership Diagram)

`v0.6.0`〜`v0.7.0` では、`TermwayState` に集中していたウィンドウ管理ロジックを [`WindowManager`](../src/compositor/window_manager.rs) (`state.wm`) として分離し、Smithay のトレイト実装を [`handlers/`](../src/compositor/handlers/mod.rs) 配下へ分割、さらにコンポジタオーケストレータの周辺責務を [`Taskbar`](../src/compositor/taskbar.rs)・[`CompositorMetrics`](../src/compositor/profile.rs)・[`env`](../src/compositor/env.rs)・[`screenshot`](../src/compositor/screenshot.rs) へ独立させています。

```mermaid
classDiagram
    class TermwayCompositor {
        -Display~TermwayState~ display
        -ListeningSocket listener
        -TermwayState state
        -TermwayRenderer renderer
        -TerminalBackend backend
        -DamageTracker damage_tracker
        -SessionManager session
        -Option~Child~ client_child
        -Taskbar taskbar
        -CompositorMetrics metrics
        +new(config: EngineConfig) Result~Self~
        +run() Result~()~
        -apply_terminal_size(new_size: TerminalSize)
        -process_terminal_input()
    }

    class Taskbar {
        +Vec~TaskbarChip~ chips
        +build(windows: &[ManagedWindow], cols: u16, has_opened: bool) Option~String~
        +chip_at_col(col: u16) Option~usize~
    }

    class CompositorMetrics {
        +bool enabled
        +u64 rendered_frames
        +u64 skipped_frames
        +record_render(dur_us: u64, damaged_tiles: usize, bytes: usize)
        +maybe_report_and_reset()
    }

    class TermwayState {
        +CompositorState compositor_state
        +XdgShellState xdg_shell_state
        +XdgDecorationState xdg_decoration_state
        +FractionalScaleManagerState fractional_scale_manager_state
        +ViewporterState viewporter_state
        +ShmState shm_state
        +SeatState~Self~ seat_state
        +DataDeviceState data_device_state
        +PopupManager popups
        +WindowManager wm
        +Option~X11Wm~ xwm
        +Seat~Self~ seat
        +KeyboardHandle~Self~ keyboard
        +PointerHandle~Self~ pointer
        +f64 scale
        +u32 physical_width
        +u32 physical_height
        +u32 width
        +u32 height
        +bool dirty
        +bool needs_clear
        +bool running
        +new(dh: &DisplayHandle, width: u32, height: u32, enable_wm: bool) Self
        +with_scale(dh: &DisplayHandle, phys_w: u32, phys_h: u32, enable_wm: bool, scale: f64) Self
        +raise_window(window_id: usize)
        +minimize_window(window_id: usize)
        +unminimize_window(window_id: usize)
        +dump_state_json() String
    }

    class WindowManager {
        +Vec~ManagedWindow~ windows
        +WindowDragState drag_state
        +Option~(usize, Instant)~ last_titlebar_click
        -usize next_id
        +alloc_id() usize
        +get(id: usize) Option~&ManagedWindow~
        +get_mut(id: usize) Option~&mut ManagedWindow~
        +bring_to_top(id: usize) bool
        +set_minimized(id: usize, minimized: bool) bool
        +top_visible_id() Option~usize~
        +cascade_offset() i32
        +resize_windows(new_w: u32, new_h: u32)
    }

    class ManagedWindow {
        +usize id
        +WindowSurface surface
        +String title
        +Point~i32, Logical~ loc
        +Size~i32, Logical~ size
        +bool active
        +bool has_ssd
        +bool is_maximized
        +bool is_minimized
        +Option~(Point, Size)~ saved_geometry
        +toggle_maximize(max_w: u32, max_h: u32)
        +update_maximized_size(max_w: u32, max_h: u32)
        +frame_geometry() Rectangle
        +titlebar_geometry() Rectangle
        +close_button_geometry() Rectangle
        +maximize_button_geometry() Rectangle
        +minimize_button_geometry() Rectangle
    }

    class WindowSurface {
        <<enumeration>>
        Wayland(ToplevelSurface)
        X11(X11Surface)
        Dummy
    }

    class WindowDragState {
        <<enumeration>>
        None
        Moving(window_id, start_mouse, start_win_loc)
        Resizing(window_id, start_mouse, start_win_size)
    }

    class TermwayRenderer {
        -PixmanRenderer renderer
        -PixmanRenderBuffer buffer
        -u32 width
        -u32 height
        +render(state: &TermwayState) Result~&[u8]~
        +resize(width: u32, height: u32) Result~()~
    }

    class TerminalBackend {
        +TerminalSize term_size
        -bool use_sixel
        +bool show_hud
        +bool needs_clear
        -Arc~(Mutex~AsyncRenderState~, Condvar)~ async_state
        -Option~JoinHandle~ worker_handle
        +render_pixels(pixels: &[u8], w: u32, h: u32, taskbar: Option~&str~)
        +resize(term_size: TerminalSize)
    }

    class DamageTracker {
        -u32 width
        -u32 height
        -u32 tile_size
        -Vec~u64~ prev_hashes
        +track_damage(rgba_pixels: &[u8]) Vec~DamageRect~
        +reset()
        +resize(width: u32, height: u32)
    }

    class SessionManager {
        -Option~Child~ dbus_child
        -Option~String~ isolated_dbus_address
        -Option~String~ ambient_dbus_address
        -Option~SecretServiceBridge~ secret_bridge
        -Option~Child~ polkit_child
        +dbus_address_for_client(cmd: &str) Option~&str~
        +start_polkit(wayland_socket: Option~&str~, x11_display: Option~&str~)
    }

    TermwayCompositor *-- TermwayState
    TermwayCompositor *-- TermwayRenderer
    TermwayCompositor *-- TerminalBackend
    TermwayCompositor *-- DamageTracker
    TermwayCompositor *-- SessionManager
    TermwayCompositor *-- Taskbar
    TermwayCompositor *-- CompositorMetrics
    TermwayState *-- WindowManager
    WindowManager *-- "0..*" ManagedWindow
    WindowManager *-- WindowDragState
    ManagedWindow *-- WindowSurface
```

---

## 2. 動的構造 (Dynamic Architecture & Runtime Behavior)

### 2.1 起動・セッション確立・スプラッシュ描画シーケンス

`termway` 起動時からクライアント GUI アプリケーションが最初のウィンドウをマップするまでの動的シーケンスです。

```mermaid
sequenceDiagram
    autonumber
    actor User as ユーザー / Terminal
    participant Main as main.rs
    participant Term as TerminalLayer<br/>(RawModeGuard / SGR 14t)
    participant Comp as TermwayCompositor
    participant XWL as XWayland / Calloop
    participant Sess as SessionManager<br/>(D-Bus / Polkit)
    participant App as Client GUI App

    User->>Main: termway [OPTIONS] -- <COMMAND>
    Main->>Term: setup_sigwinch() & query_graphics_protocol()
    Term-->>Main: GraphicsProtocol (Kitty or Sixel)
    Main->>Comp: TermwayCompositor::new(config)
    Comp->>Term: TerminalSize::query() (TIOCGWINSZ + \x1b[16t / \x1b[14t)
    Term-->>Comp: cols, rows, cell_width_px, cell_height_px
    Comp->>Comp: Wayland ソケット生成 (wayland-N)
    Comp->>Sess: SessionManager::new()<br/>(隔離 D-Bus 起動 + SecretServiceBridge + Snap シム生成)
    Comp->>XWL: XWayland::spawn() (/tmp/termway_wrap 経由)

    Main->>Comp: compositor.run()
    Comp->>Term: RawModeGuard::enter()<br/>(Raw mode, Alternate Screen \x1b[?1049h, Mouse \x1b[?1003h\x1b[?1006h, OSC 22 Cursor, CSI u, OSC 2 Title)
    XWL-->>Comp: XWaylandEvent::Ready (:DISPLAY)
    Comp->>XWL: X11Wm::start_wm() & X11 shape 接続

    loop 最初のウィンドウがマップされるまで (最大4秒)
        Comp->>Comp: TermwayRenderer::render_splash()<br/>(グラデーション ">_ TERMWAY" + カーネル風テレメトリログ)
    end

    Comp->>Sess: update_activation_environment() & start_polkit()
    Comp->>App: Command::spawn()<br/>(WAYLAND_DISPLAY, DISPLAY, DBUS_SESSION_BUS_ADDRESS)
    App->>Comp: wl_surface.commit / X11 MapRequest
    Comp->>Comp: state.show_splash = false<br/>state.needs_clear = true (全画面クリア後 GUI 表示へ移行)
```

---

### 2.2 イベント駆動メインループと非同期レンダリングパイプライン (Double-Buffering)

`TermwayCompositor::run` のメインスレッド（統一 FD ポーリング + Calloop + Wayland ディスパッチ）と、`TerminalBackend` の 2 つの専用ワーカースレッド（`termway-async-render` [Encode] および `termway-async-write` [Write]）間の非同期 2 段パイプライン動作を示します。

- **統一 FD ポーリングとフレームペーシング (`--fps`)**: `stdin`・Wayland `ListeningSocket`・`display.backend().poll_fd()` の 3 記述子を単一の `nix::poll` で一括監視することでアイドル時の CPU 使用率を 0% に保ちつつ、`--fps`（デフォルト 30fps）のフレーム間隔に基づいて連続コミット時の再描画頻度を適応的に制御します。
- **入力とイベント処理の非ブロッキング化**: 画像エンコード（Sixel 減色や Kitty zlib/JPEG 圧縮）と PTY 送信は別スレッドで実行されるため、高解像度描画中でもマウス・キー入力は遅延なく処理されます。
- **Double-Buffering パイプライン分離 (M3 / ADR-0005)**:
  - **Encode スレッド (`termway-async-render`)**: 状態を持つエンコーダ（Sixel / Kitty / SIMD JPEG）を単一所有（INV-2）。2 面の `EncodedFrame` スロットから空きスロットを獲得し、前フレームの PTY 送信と並行して次フレームをエンコード。
  - **Write スレッド (`termway-async-write`)**: POSIX `writev` によるゼロコピー scatter-gather 出力（INV-3）。`ready` キューからスロットを取り出して PTY 送信し、完了後に `free` プールへ返却。
  - **順序保証と非欠落 (INV-1)**: 端末側の画像参照状態・差分状態を守るため、エンコード済みのフレームは絶対に破棄（Drop）せずランデブー待機します。
- **最新フレーム間引き (Frame Dropping) とゼロアロケーション再利用**: エンコード前の `pending_job` でのみ古いフレームを上書き破棄し、PTY バッファブロートを完全に防ぎます。また、ピクセルバッファは `spare_buffer` としてメインスレッドへ返却・再利用されます。

```mermaid
sequenceDiagram
    autonumber
    participant TermIn as Terminal stdin &<br/>Wayland FDs
    participant Main as Main Thread<br/>(TermwayCompositor)
    participant State as TermwayState & WM
    participant Pixman as TermwayRenderer &<br/>DamageTracker (AVX2)
    participant Queue as AsyncRenderState<br/>(Mutex + Condvar)
    participant Worker as Worker Thread<br/>(termway-async-render)
    participant TermOut as Terminal stdout

    loop イベントループ (統一 nix::poll + --fps フレームペーシング)
        Main->>State: event_loop.dispatch(0ms) (XWayland / X11Wm イベント処理)
        opt SIGWINCH 受信時
            Main->>Main: apply_terminal_size()<br/>(Renderer / DamageTracker / WM.resize_windows)
        end

        Main->>TermIn: nix::poll([stdin, listener, display_fd], poll_timeout_ms)
        opt 端末入力あり (SGR Mouse / Key / Bracketed Paste / OSC 52)
            TermIn-->>Main: Raw bytes
            Main->>State: process_terminal_input()<br/>(SgrMouseParser / KeyboardParser -> Seat / WM 操作)
        end

        Main->>State: display.dispatch_clients() & flush_clients()
        Note over State: クライアントの commit / メニュー操作 / 移動により<br/>state.dirty = true がセットされる

        opt state.dirty == true && frame_interval 経過
            Main->>Pixman: renderer.render(&state) [単一パス合成]
            Pixman-->>Main: RGBA8888 pixels (&[u8])
            Main->>Pixman: damage_tracker.track_damage(pixels) [AVX2 SIMD]
            Pixman-->>Main: Vec<DamageRect>
            opt !damage.is_empty() || taskbar_changed || needs_clear
                Main->>Queue: render_pixels(pixels, w, h, taskbar)<br/>(pending_job 更新・古い未処理フレームは上書き破棄)
                Queue->>Worker: cvar.notify_one()
            end
            Main->>State: send_frames_surface_tree(time)<br/>state.dirty = false
        end
    end

    par バックグラウンド 2段パイプライン (Double-Buffering)
        Worker->>Queue: pending_job.take()
        Worker->>Worker: Sixel / Kitty / SIMD JPEG エンコード (AVX2/NEON)
        Worker->>Queue: spare_buffer = Some(job.pixels) (バッファ返却・再利用)
        Worker->>Worker: EncodedFrame スロットへ格納 & ready へランデブー引き渡し
        Note over Worker: Write スレッドが並行して PTY 送信中も<br/>Encode スレッドは free スロットで次フレーム先行処理
        Worker->>TermOut: writev_all([prefix, payload, suffix]) (ゼロコピーアトミック送信)
    end
```

---

### 2.3 ウィンドウライフサイクルと状態遷移 (Window State Machine)

内蔵ウィンドウマネージャ（[`WindowManager`](../src/compositor/window_manager.rs) / [`ManagedWindow`](../src/compositor/window.rs)）における各ウィンドウの状態遷移図です。

- **初期配置**: プライマリウィンドウおよび独立アプリウィンドウは、ターミナルの限られた表示領域を最大限活かすため初期状態で**最大化 (`Maximized`)** され、同時に画面解像度の **80%・中央配置** の矩形が `saved_geometry` として保存されます（ダイアログや子ウィンドウはクライアント指定サイズの `Floating` で開きます）。
- **最大化解除 (`Unmaximize`)**: タイトルバーの `[□]` ボタンクリックまたはタイトルバーのダブルクリックにより、保存された 80% 中央サイズへ復元されます。Wayland クライアントが次フレームをコミットするまでの間、`unmaximize_pending` フラグにより古いフルスクリーンバッファのはみ出し描画を抑止し、背景をクリーンに保ちます。
- **最小化 (`Minimized`)**: `[-]` ボタンまたは最下部タスクバーチップのクリックにより非表示化され、レンダリング対象から除外されるとともに、背後の可視ウィンドウへ自動的にキーボードフォーカスが移譲されます。

```mermaid
stateDiagram-v2
    [*] --> Maximized: プライマリ / 独立ウィンドウ生成<br/>(saved_geometry = 画面の80%中央)
    [*] --> Floating: 子ダイアログ / ツールウィンドウ生成

    state Maximized {
        [*] --> FullscreenActive: loc=(0, 23), size=(W, H-23)<br/>is_maximized = true
        FullscreenActive --> FullscreenResized: SIGWINCH 端末リサイズ<br/>(update_maximized_size で新解像度へ即時追従 &<br/>saved_geometry も新解像度の80%中央に更新)
        FullscreenResized --> FullscreenActive
    }

    state Floating {
        [*] --> NormalIdle: 通常待機 (ドラッグなし)
        NormalIdle --> Moving: タイトルバー左ドラッグ開始
        Moving --> NormalIdle: マウスボタン解放<br/>(画面境界クランプ適用)
        NormalIdle --> Resizing: 右下ハンドル左ドラッグ開始
        Resizing --> NormalIdle: マウスボタン解放<br/>(最小 160x100 / 画面境界クランプ)
    }

    Maximized --> Floating: [□] ボタン or タイトルバーWクリック<br/>(toggle_maximize: 80%中央へ復元,<br/>unmaximize_pending = true, dirty = true)
    Floating --> Maximized: [□] ボタン or タイトルバーWクリック<br/>(現在位置・サイズを saved_geometry に保存し最大化)

    Maximized --> Minimized: [-] ボタン or アクティブ時タスクバーチップクリック<br/>(is_minimized = true, 次の可視ウィンドウへフォーカス移譲)
    Floating --> Minimized: [-] ボタン or アクティブ時タスクバーチップクリック<br/>(is_minimized = true, 次の可視ウィンドウへフォーカス移譲)

    Minimized --> Maximized: タスクバーチップ [id: title _] クリック<br/>(最小化前に Maximized だった場合、最前面へ復元)
    Minimized --> Floating: タスクバーチップ [id: title _] クリック<br/>(最小化前に Floating だった場合、最前面へ復元)

    Maximized --> [*]: [×] ボタン (send_close) / アプリ終了
    Floating --> [*]: [×] ボタン (send_close) / アプリ終了
    Minimized --> [*]: アプリ終了
```

---

### 2.4 マウスイベントのヒットテスト・ルーティング優先順位

ターミナルから受信した SGR マウスイベント（標準 SGR 1006 セル単位、または DECSET 1016h SGR-Pixels ピクセル単位）は、`src/compositor/input.rs` の `dispatch_mouse_event` において以下の優先順位（Z-order の手前側優先）でルーティングされます。

```mermaid
flowchart TD
    MouseEv["SGR 1006 / 1016h マウスイベント受信<br/>(col, row, button, action)"] --> CheckTaskbar{"1. 最下行<br/>タスクバーチップ上の左クリック？"}

    CheckTaskbar -->|"Yes"| TaskbarAction["対象ウィンドウが Minimized なら Unminimize & Raise<br/>Active なら Minimize<br/>非Active なら Raise & Focus"]
    CheckTaskbar -->|"No"| MapCoord["セル座標 (col, row) または<br/>ピクセル座標 (col-1, row-1) を<br/>コンポジタピクセル座標 (px, py) へ変換"]

    MapCoord --> CheckDrag{"2. ドラッグ中？<br/>(WindowDragState::Moving / Resizing)"}
    CheckDrag -->|"Yes (Drag)"| UpdateDrag["ウィンドウ位置 / サイズ更新<br/>(画面境界クランプ + Wayland/X11 Configure)"]
    CheckDrag -->|"Yes (Release)"| EndDrag["WindowDragState::None へリセット"]
    CheckDrag -->|"No"| CheckPopup{"3. Wayland XDG Popup または<br/>X11 Override-Redirect メニュー上？"}

    CheckPopup -->|"Yes"| RoutePopup["最前面ポップアップ / メニューサーフェスへ<br/>pointer.motion / pointer.button を直接転送"]
    CheckPopup -->|"No (ポップアップ表示中の外部クリック)"| DismissPopup["PopupManager::dismiss_popup()<br/>& X11 メニューフォーカス解除"]

    DismissPopup --> CheckWM
    CheckPopup -->|"No"| CheckWM{"4. 可視 ManagedWindow<br/>(Z-order 逆順: 最前面から検査)"}

    CheckWM -->|"ヒット"| RaiseWin["raise_window(id)<br/>& キーボード / DataDevice フォーカス更新"]
    RaiseWin --> CheckButtons{"タイトルバー / 装飾領域？"}
    CheckButtons -->|"[×] 閉じるボタン"| CloseAct["Wayland send_close() / X11 close()"]
    CheckButtons -->|"[□] 最大化ボタン or Wクリック"| MaxAct["toggle_maximize() & Configure"]
    CheckButtons -->|"[-] 最小化ボタン"| MinAct["minimize_window(id)"]
    CheckButtons -->|"タイトルバー本体"| StartMove["WindowDragState::Moving 開始"]
    CheckButtons -->|"右下リサイズハンドル"| StartResize["WindowDragState::Resizing 開始"]
    CheckButtons -->|"クライアント描画領域"| ForwardClient["under_from_surface_tree によりサブサーフェスを探索<br/>クライアント相対座標 (sx, sy) を算出し<br/>Smithay PointerHandle (motion / button / axis) へ転送<br/>※Wayland規約に従い motion と axis/button を<br/>独立した wl_pointer.frame で分離送出"]
```

> [!NOTE]
> **Wayland ポインタフレーム分離と GTK3/WebKitGTK/Tauri 互換性**:
> Wayland プロトコル（`wayland.xml` `wl_pointer.frame` v5+）では、`motion`・`button`・`axis` の各論理グループごとに `wl_pointer.frame` を送出することが規定されています。
> GTK3 (`libgdk-3.so`) の内部実装（`gdk_wayland_seat_flush_frame_event`）では、同一フレーム内に `motion`（`frame->event`）と `axis`（`frame->delta`）が同居していると、`motion` イベントを配送した直後に早期リターンして後続のスクロールイベント生成をスキップする構造になっています。
> `termway` では、ホイールイベント（垂直 `WheelUp`/`WheelDown` および水平 `WheelLeft`/`WheelRight`）受信時に `pointer.motion(...)` 送出直後に必ず `pointer.frame(state)` を発行し、その後に `pointer.axis(...)` と `pointer.frame(state)` を送出することで、GTK3 / Tauri アプリ（`openidea` 等）におけるスクロールイベントの完全な配送とスムーズな 2D スクロールを保証しています（詳細は [ADR-0004](adr/0004-wayland-pointer-frame-separation-and-horizontal-scroll.md) 参照）。

---

### 2.5 セッション終了判定ステートマシン (Forking GUI App Lifecycle)

`gvim` や `gnome-terminal` のように起動直後に親プロセスが `fork()` して `exit(0)` するアプリケーションや、スプラッシュウィンドウを閉じてからメインウィンドウを開くアプリケーションに対応するため、`TermwayCompositor` はプロセス状態とウィンドウ枚数の組み合わせで終了判定を行います。

```mermaid
stateDiagram-v2
    [*] --> WaitingFirstWindow: クライアントプロセス起動<br/>(has_opened_windows = false)

    WaitingFirstWindow --> ActiveSession: ウィンドウが1枚以上オープン<br/>(has_opened_windows = true)
    WaitingFirstWindow --> StartupGracePeriod: 親プロセスが exit(0) で終了<br/>(gvim / ランチャー等の fork 想定)
    WaitingFirstWindow --> ErrorExit: 親プロセスが非ゼロ終了コードで異常終了<br/>(stderr ログを抽出してエラー表示)

    StartupGracePeriod --> ActiveSession: 6秒以内に子プロセスがウィンドウをオープン
    StartupGracePeriod --> ErrorExit: 6秒経過してもウィンドウが1枚も開かない

    ActiveSession --> CloseGracePeriod: 全ウィンドウがクローズ (active_window_count == 0)<br/>かつ子プロセスがまだ生存中
    ActiveSession --> CleanExit: 全ウィンドウがクローズ (active_window_count == 0)<br/>かつ子プロセスも終了済み

    CloseGracePeriod --> ActiveSession: 3秒以内に次のウィンドウがオープン<br/>(ダイアログ→メイン画面遷移など)
    CloseGracePeriod --> CleanExit: 3秒経過してもウィンドウが0枚のまま

    ActiveSession --> CleanExit: ユーザーが Ctrl-Q を押下
    CleanExit --> [*]: RawModeGuard の drop による端末復元
    ErrorExit --> [*]: RawModeGuard の drop による端末復元
```

---

## 3. 主要サブシステムの技術詳細

### 3.1 プロトコルエンコードと SIMD 高速化 (`src/protocol/`, `src/display/`)

1. **Kitty Graphics Protocol (`src/protocol/kitty.rs`)**:
   - **RFC 1950 zlib 圧縮 (`o=z`) & ゼロアロケーション再利用 (`KittyStreamEncoder`)**: RGBA8888 ピクセルデータを `miniz_oxide` の `CompressorOxide` インスタンス再利用（`reset()`）によりヒープ確保なしで圧縮し、中間文字列を介さず直接 Base64 4096 バイトチャンクへストリーミング出力（`a=T,f=32,o=z,i=1,q=2,C=1,z=-2147483648`）。
   - **Kitty Graphics Protocol `f=101` JPEG 拡張 (`src/protocol/jpeg.rs`)**: Noctty 等の対応端末向けに、高速整数 AAN FDCT および YCbCr 4:2:0 サブサンプリングによる純粋 Rust 製ゼロアロケーション Baseline JPEG エンコーダを統合。動画フレームの PTY 転送帯域を従来の zlib 比でさらに 80〜85% 削減（1080p で約 300KB → 40〜60KB）。非対応端末向けには `a=q,f=101` クエリプローブまたは環境変数 `TERMWAY_KITTY_JPEG` / CLI オプションによる動的フォールバック（`f=32,o=z`）を保証。
   - **複数の互いに素なオーバーレイによる部分矩形プレースメント転送 (`encode_frame_into`, [ADR-0006](adr/0006-multiple-disjoint-partial-overlays.md))**: タイル差分（`DamageTracker`）の各ダメージ矩形を文字セル境界へ外接スナップし、重なる・辺を共有する既存オーバーレイを吸収して、最大 8 個の互いに素なオーバーレイ（`i=2..9, p=1, q=2`）として管理。そのフレームのダメージに触れたオーバーレイだけを 1 パス RGB565 量子化＋zlib 圧縮（または直接 JPEG 変換、JPEG 時はオーバーレイ 1 個）して `\x1b[{row};{col}H` へ部分配置転送し、離れた領域（カーソルと時計、2 つのウィンドウ）が変化しても画面全体を再送しない。オーバーレイが覆った領域はリベースまで覆われ続ける不変条件により移動オブジェクト（`xeyes`、カーソル、ウィンドウドラッグ）の残像（Ghosting）を完全根絶。全オーバーレイの合計面積が 75% を超えた場合や膨張時は適応的リベース（1 フレーム全画面更新＋1×1 透明ダミーピクセルによる全オーバーレイの非破壊中和）を実行。固定画像 ID によるインプレース上書きにより、YouTube 等の定点動画再生時も不要な全画面フォールバックなしに無期限・低遅延な部分ストリーミングを継続。
   - **最背面レイヤ配置 (`z=-2147483648`) と最下行保護 (`rows - 1`)**: 画像をテキストレイヤより背面に配置し、さらに描画行数を `term_rows - 1` に制限することで、最下行のタスクバーおよびステータスオーバーレイ文字列との重なりを防止。
   - **透過モード (`--transparent`, [ADR-0009](adr/0009-transparent-mode-straight-alpha.md))**: `TermwayRenderer` が背景をアルファ 0 でクリアし、フレーム末尾（装飾・インジケータ・スプラッシュ描画後）で Pixman の乗算済み RGBA を `unpremultiply_rgba_in_place` によりヒープ確保なしで非乗算 RGBA へインプレース変換してから `f=32` で送出。ウィンドウの透明部分に端末の背景が表示される。半透明のオーバーレイが古いベース画像と合成されるのを防ぐため、`TerminalBackend::set_kitty_transparent` により Encode スレッドが毎フレーム部分オーバーレイを無効化し、アルファを持たない JPEG (`f=101`) も無効化。PTY 転送（zlib `o=z` / `--no-compress`）でセルグリッドに整列したフレームは、16x4 セルのタイル画像（固定画像 ID `16+n`、ベース画像と同じ `z`）に分割し、ダメージに触れたタイルだけを再送する（`KittyStreamEncoder::set_tiled`, [ADR-0010](adr/0010-transparent-mode-cell-aligned-tiles.md)）。各タイルは自分自身を置き換えるだけで他の画像と重ならない。SHM 転送・整列しないフレーム・1024 タイル超は全画面フレーム（`i=1`）を再送。Sixel 時は無視。
2. **Sixel Graphics Protocol (`src/protocol/sixel.rs`)**:
   - **6 行ダーティバンドキャッシュ (`SixelStreamEncoder`)**: 6 ピクセル高の水平バンドごとに FNV-1a ハッシュとエンコード済み Sixel バイト列をキャッシュし、前フレームと同一のバンドは減色・走査を完全スキップしてキャッシュから即時結合（カーソル移動等の部分更新を約 4.3ms → 0.34ms へ 92〜95% 高速化）。
   - **AVX2 / ARM NEON SIMD RGB332 減色 (`quantize_rgb332_avx2`, `quantize_rgb332_neon`)**: x86_64 では AVX2（8 ピクセル/32 バイト単位）、aarch64 では ARM NEON（16 ピクセル/64 バイト単位）を用いて RGBA から 8-bit RGB332 カラーインデックスへ一括ベクトル変換。
   - **AVX2 + `tzcnt` / ARM NEON ビットマスク走査**: 6 ピクセル高のバンドごとに、x86_64 では 32 列単位で `_mm256_cmpeq_epi8` + `_mm256_movemask_epi8` と `trailing_zeros()`、aarch64 では 16 列単位で `vceqq_u8` と 6 行重み付け加算による直接 Sixel ASCII 生成を実行し、1080x720 フルフレーム初回を約 3.7ms でエンコード。
3. **フレームバッファ色空間変換 (`src/display/framebuffer.rs`)**:
   - **AVX2 / ARM NEON BGRX → RGBA 変換 (`copy_bgrx_to_rgba_neon`)**: aarch64 では `vld4q_u8` および `vst4q_u8` の 4 要素構造体一括ロード/ストア命令を活用し、BGRX から RGBA へのチャンネル並べ替えと Alpha=255 付与を CPU レジスタ上で 16 ピクセル単位で瞬時に完結。
4. **タイル差分検出 (`src/display/damage.rs`)**:
   - 画面を 32x32 ピクセルのタイルに分割し、x86_64 では AVX2 (`_mm256_mullo_epi32` + `_mm256_xor_si256`)、aarch64 では ARM NEON (`uint64x2_t` レーン並列積和) による並列ハッシュで前回フレームと比較（1080x720 画面の差分スキャン約 0.14〜0.20ms）。
5. **Synchronized Output (`\x1b[?2026h` ... `\x1b[?2026l`)**:
   - フレーム画像・タスクバー・HUD の出力全体を DEC Mode 2026（同期更新ブロック）で囲み、ティアリングや画面のチラつきを防止。

---

### 3.2 双方向クリップボード同期 (`src/compositor/handlers/seat.rs`, `src/compositor/input.rs`)

- **GUI → ホスト端末 (Copy)**:
  - Wayland クライアントが `wl_data_device.set_selection` を発行、または XWayland クライアントが X11 `CLIPBOARD` / `PRIMARY` セレクションを更新した際、`SelectionHandler::new_selection` が発火。
  - パイプ経由で UTF-8 テキストを読み取り、Base64 エンコードして OSC 52 シーケンス（`\x1b]52;c;<base64>\x07`）を端末へ送信し、ホスト OS のクリップボードへ即時同期。
- **ホスト端末 → GUI (Paste)**:
  - 端末側でのペースト（Bracketed Paste `\x1b[200~...\x1b[201~`）または `Ctrl+V` 押下時、ホスト側のテキストをコンポジタ側セレクション（`set_data_device_selection` / XWM セレクション）へセットした上で、フォーカス中のクライアントへ貼り付けキーイベントまたは Wayland データパイプを供給。

---

### 3.3 ハイブリッド D-Bus セッションと Secret Service 中継 (`src/session/`)

- **デュアル D-Bus ルーティング**:
  - `gnome-terminal` などの単一インスタンス型アプリがホストの既存デスクトップ（`:0`）へ吸い込まれるのを防ぐため、専用 `dbus-daemon --session` による隔離バスを生成。
  - 一方、Ubuntu の Snap 版 `firefox` や `xdg-open` など、ホストの `systemd --user` による cgroup スコープ生成（`snap-confine`）を要求するアプリには、起動コマンド判定および `PATH` ラッパーシムによってホストの Ambient バスを自動ルーティング（詳細は [ADR-0001](adr/0001-hybrid-dbus-session-routing.md) を参照）。
- **Secret Service ブリッジ (`src/session/secret_bridge.rs`)**:
  - 隔離 D-Bus セッション内で動く VS Code や Chromium 等がホストの GNOME Keyring / KWallet にアクセスできるよう、隔離バス上の `org.freedesktop.secrets` メソッド呼び出し・シグナルをホストの Ambient バスへ双方向中継。

---

### 3.4 Wayland Fractional Scale / Viewporter & HiDPI 制御 (`src/compositor/`)

1. **論理座標系と物理座標系の完全分離**:
   - コンポジタ内部のウィンドウマネージャ（`WindowManager`、`ManagedWindow.loc`、`ManagedWindow.size`）、リサイズ/ドラッグ境界、および SGR マウスイベント座標（`src/compositor/input.rs`）はすべて **論理座標空間 (Logical Coordinates)** で一元管理（`loc_x = px / scale`, `loc_y = py / scale`）。
   - 一方、Pixman オフスクリーン描画バッファ、ダメージ差分トラッカー、および Sixel/Kitty プロトコルエンコーダは **物理ピクセル空間 (Physical Coordinates)** で動作。
2. **Wayland Fractional Scale (`wp_fractional_scale_v1`)**:
   - `FractionalScaleManagerState` および `FractionalScaleHandler` を実装し、クライアントからのリクエストに対して `preferred_scale(120分の1単位)` を即時通知。クライアントは 1.25x / 1.5x / 2.0x などの任意スケールに正確にラスタライズされた高精細バッファを直接提出可能。
3. **Wayland Viewporter (`wp_viewporter`)**:
   - `ViewporterState` および `delegate_viewporter!` により、クライアントが論理寸法と異なるアスペクト比やスケールでサブサーフェスを提出した場合でも、Smithay のバッファコミットハンドラ（`on_commit_buffer_handler`）と連携して自動クロップ＆スケーリングを保証。
4. **整数/小数スケール適応描画**:
   - `TermwayRenderer` はサーフェスツリー描画時に `render_elements_from_surface_tree` に物理座標位置（`to_phys(window.loc)`）と `Scale<f64>` を指定。小数スケール対応クライアントの高精細バッファは等倍クリア描画され、非対応レガシーアプリはピクセル補正により正しい画面サイズでレンダリング。
   - タイトルバー・枠線・フォントレンダラ（`DecorationRenderer`）も指定スケール倍率（`scale`）を乗算して自動スケーリング。

---

### 3.5 ゼロアロケーション・タイムライントレーシング (`src/trace/`)

パフォーマンス診断およびフレームドロップ・入力遅延のナノ〜マイクロ秒解析のため、ホットパスでのヒープ確保ゼロのタイムライントレーサーを内蔵しています（詳細は [docs/design/trace/README.md](design/trace/README.md) および [ADR-0003](adr/0003-zero-allocation-time-line-tracer.md) を参照）。

1. **32バイト固定長イベントモデル (`TraceEvent`)**:
   - `ts_us (8B)`, `dur_us (4B)`, `id (4B)`, `arg1 (4B)`, `arg2 (4B)`, `arg3 (2B)`, `lane (1B)`, `phase (1B)`, `thread_id (2B)`, `event_id (2B)` の計 32 バイト固定長 `Copy` 構造体。
   - `Phase`（Complete, Instant, FlowStart, FlowEnd, Counter, Metadata）により Chrome Trace Event JSON 形式と 1-to-1 マッピング。
2. **スレッド独立リングバッファ (`ThreadRing`)**:
   - `Main` スレッドと `AsyncRender` ワーカースレッドそれぞれが独立した固定長リングバッファを持ち、平時は競合のない排他制御で超低オーバーヘッド書き込み。
   - バッファ満杯時は `drop-oldest`（最新のイベントを常に保持）と `overflow` カウンタ加算を実施。
3. **高頻度マウス移動のインプレース共結成 (Motion Coalescing)**:
   - DECSET 1016h（SGR-Pixels）等の高頻度マウス移動イベントは、リング内の直前イベントが `InputMotionCoalesce` の場合にスロットを消費せずインプレース合算（カウント加算＋最新座標更新＋経過時間延長）。
4. **跨スレッド `frame_id` 非同期フローと PTY 滞留監視**:
   - メインスレッドの `EnqueueSubmit`（`ph:"s"`）からワーカースレッドの `FrameComplete`（`ph:"f"`）まで同一の `frame_id` で追跡可能。
   - `BackendDrop` によりワーカースレッドのキュー滞留によるフレームドロップ原因（破棄フレーム ID・置換フレーム ID・待機時間）を可視化。
   - `ioctl(STDOUT_FILENO, TIOCOUTQ)` により PTY 送信キューの滞留バイト数を取得し、ネットワークや端末側の読み取り遅延を分離測定。
5. **ウィンドウ管理 (WM) カウンタトラック**:
   - ウィンドウ状態遷移（0: Minimized, 1: Floating, 2: Maximized）をウィンドウ ID ごとのカウンタトラック（`win_{id}_state`, `ph:"C"`）として出力し、Perfetto 上でステップグラフとして可視化。
6. **障害復元・事後解析連携**:
   - `SIGUSR1` / `SIGUSR2` や `--trace-flush-secs` による連番スナップショット出力。
   - panic 発生時、端末安全復元完了後に `Once` ガード付きでトレースバッファを自動ダンプ。

