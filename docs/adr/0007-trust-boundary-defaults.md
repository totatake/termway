# ADR-0007: クリップボード・シークレット中継の信頼境界既定値と制限方針

* **ステータス**: 承認済 (Accepted)
* **日付**: 2026-12-11
* **対象コンポーネント**: `src/session/secret_bridge.rs`, `src/session/mod.rs`, `src/compositor/handlers/seat.rs`, `src/compositor/mod.rs`, `src/main.rs`
* **関連文書**: [ロードマップ §16（フェーズ 30）](../roadmap.md#16-次期ロードマップv0260-計画未着手)

---

## 1. コンテキストと課題 (Context)

`termway` は Wayland/X11 アプリケーションをターミナル内でシームレスに動かすため、ホスト側との橋渡し機能を備えています：
1. **D-Bus Secret Service 中継 (`org.freedesktop.secrets`)**: 隔離セッションバスからホストのキーリングへ接続し、VS Code や Chromium 等が資格情報を保存・取得できるようにする。
2. **OSC 52 クリップボード双方向同期**: `Clipboard` (`c`) および `Primary` (`p`) セレクションをホスト OS クリップボードへ同期する。
3. **Polkit 認証エージェント**: 特権操作時の認証ダイアログを起動する。
4. **一時ディレクトリ・Xwayland ラッパー・解像度／ペースト境界**: `XDG_RUNTIME_DIR` や `stdin` 経由の外部入力を受ける。

一方で、これらを無制限に開放すると、隔離されたサブプロセスや悪意あるアプリからの過大なメモリ確保・認証情報削除・クリップボード漏洩・スレッド枯渇リスクが生じます。同時に、全機能を既定無効（opt-in）にすると、`termway` の主要ユースケースである「起動直後からそのままデスクトップ並みに使える UX」が損なわれます。

## 2. 決定事項 (Decision)

**「利便性の高い標準機能は安全境界・上限ガードを課した上で既定有効（Default-Enabled）とし、厳格な環境向けに CLI / 環境変数による明示的なオプトアウト（Opt-Out）を提供する」**方針を採択します。

### 2.1 各信頼境界の既定値・オプトアウト・上限制御
1. **Secret Service Bridge (`org.freedesktop.secrets`)**
   - 既定有効。無効化オプションとして `--no-host-keyring`（`TERMWAY_NO_HOST_KEYRING=1`）を提供。
   - **Deny-by-default Allow-list (`is_allowed_secret_call`)**: `/org/freedesktop/secrets` 配下のパスと標準 Secret Service / D-Bus イントロスペクションインターフェースのみを許可し、`org.freedesktop.Secret.Collection::Delete` 等の破壊的操作や範囲外パス・インターフェースを拒否する。
   - **メモリ・保留上限**: `MAX_MESSAGE_SIZE = 4 MiB`（`4 * 1024 * 1024`）、`MAX_PENDING_REPLIES = 256`、`checked_add` による配列・ボディ境界検証を強制する。
2. **OSC 52 クリップボード同期**
   - `Clipboard` (`c`) と `Primary` (`p`) の双方を既定有効とし、無効化オプション `--no-osc52`（`TERMWAY_NO_OSC52=1`）を提供。
   - 読み取りを `1 MiB` 上限かつ `nix::poll::poll`（`1000ms` タイムアウト）で保護し、同時読み取りスレッド数を `MAX_ACTIVE_CLIPBOARD_READERS = 2`（RAII `ClipboardReaderGuard`）へ制限する。また、デバッグログへの平文クリップボード内容出力を禁止する。
3. **Polkit 認証エージェント**
   - 既定有効とし、無効化オプション `--no-polkit`（`TERMWAY_NO_POLKIT=1`）を提供。
4. **ランタイムディレクトリ・解像度・ペースト境界**
   - Snap ランチャーシム配置先は UID 所有かつ非シンボリックリンクの有効な `XDG_RUNTIME_DIR` に限定し、`/tmp` フォールバックを禁止する（シム名の `/`・空白・制御文字も拒否）。
   - 仮想ディスプレイ解像度の上限を `8K UHD`（`MAX_DISPLAY_WIDTH = 7680`、`MAX_DISPLAY_HEIGHT = 4320`）にクランプする。
   - 未完了の Bracketed Paste バッファは `MAX_PASTE_BUFFER_BYTES = 1 MiB` 超過時に破棄する。

### 2.2 `unsafe` / `libc` から `std` / `nix` への段階移行スコープ
- **移行対象**: `isatty`（`std::io::IsTerminal` / `nix::unistd::isatty`）、`getuid`（`nix::unistd::getuid`）、`kill`（`nix::sys::signal::kill`）、`access`（`nix::unistd::access`）等の単純なシステムコール呼び出しは安全なラッパーへ移行する。
- **対象外（INV-5・ゼロアロケーション保護）**: `writev`（`src/backend/vectored.rs`）、`ioctl`（`TIOCOUTQ` / `TIOCGWINSZ`）、`PR_SET_PDEATHSIG`、シグナルハンドラ、および `RawModeGuard` の非同期シグナル安全な端末復元経路（INV-5）は `libc` 直接呼出しを維持し、パニック安全・ゼロアロケーション保証を最優先する。

## 3. 検討した代替案 (Alternatives)

- **代替案 A: OSC 52 / Secret Service / Polkit を既定無効（opt-in）にする**
  - *不採用理由*: SSH 越しに VS Code / Chromium / `gparted` を開いた際にコピペや資格情報保存が動かず、利用者が原因切り分けに迷うため。
- **代替案 B: `RawModeGuard` や `writev` まで含め `libc` 依存を全廃する**
  - *不採用理由*: 端末復元経路（`EMERGENCY_STATE` からの直接 `write` / `tcsetattr`）やホットパス I/O はアロケーションや複雑なラッパーを挟まないことが INV-5 と性能要件に直結するため。

## 4. トレードオフと帰結 (Consequences)

- **メリット**: 既定 UX を損なわず、`--no-osc52` / `--no-host-keyring` / `--no-polkit` によりセキュリティ要件の厳しい環境にも即応できる。また、Allow-list により動的 `libsecret` パス（`/org/freedesktop/secrets/session/...` 等）を保ちつつ範囲外呼び出しを遮断できる。
- **制約・注意点**: `cargo-fuzz` による外部入力（`SgrMouseParser` / `KeyboardParser` / `sanitize_terminal_text` / `secret_bridge::Message`）の継続的検証と、`--no-default-features` / `clippy -D warnings` ゲート（フェーズ 29）を組み合わせて回帰を防ぐ必要がある。
