# ADR-0008: 設定読込の優先順位階層（CLI > 環境変数 > `config.toml`）

* **ステータス**: 承認済 (Accepted)
* **日付**: 2026-12-12
* **対象コンポーネント**: `src/config.rs`, `src/main.rs`, `src/lib.rs`, `tests/unit_config.rs`, `tests/integration_pipeline.rs`
* **関連文書**: [ロードマップ §16（フェーズ 35）](../roadmap.md#16-次期ロードマップv0280-計画)

---

## 1. コンテキストと課題 (Context)

`termway` の機能拡充に伴い、CLI フラグおよび `TERMWAY_*` 環境変数が 20 種類以上に増加し、SSH 先環境や開発プロジェクトごとの定型起動設定を毎回コマンドラインやラッパースクリプトに記述する負担が高まっていました（ギャップ `G-7`）。

導入にあたっては以下の制約を満たす必要がありました：
1. `--locked` オフラインビルド互換性と最小依存ポリシーを維持し、外部の `toml` / `serde` クレートを増やさないこと。
2. 従来の CLI フラグ・`TERMWAY_*` 環境変数での運用や既存スクリプトの挙動を一切壊さないこと。
3. 「今どの設定値がどのレイヤーから採用されたか」をユーザーが即座に診断できること。

## 2. 決定事項 (Decision)

### 2.1 設定ファイル形式とパス解決
- **形式**: 外部依存ゼロの純粋 Rust 製 TOML サブセットパーサ（`src/config.rs`）を採用する。
  - `#` コメント、トップレベルのフラットな `key = value` 記述、および `[display]` / `[protocol]` / `[performance]` / `[security]` / `[trace]` セクション見出しの双方を許容する。
  - 未知のセクション・未知のキー・型不一致・範囲外値（例：`fps` が `1..=240` 外、`scale` が `0.25..=4.0` 外）は、`ファイルパス:行番号` 付きの厳格なエラーとして即座に拒否する（サイレント無視を禁止）。
- **読込パス解決**:
  1. CLI `--config <PATH>`（最優先・存在必須）
  2. 環境変数 `TERMWAY_CONFIG`（存在必須）
  3. 既定パス：`$XDG_CONFIG_HOME/termway/config.toml`、未設定時は `$HOME/.config/termway/config.toml`（ファイル未存在時はエラーにせずデフォルト継続、存在して不正な場合はエラー）

### 2.2 優先順位階層（Precedence）
環境変数レイヤーを持つ設定項目は次の 4 層で評価し、環境変数を持たない設定項目は環境変数層を飛ばした 3 層（`CLI フラグ > config.toml > デフォルト値`）で評価する：

$$\text{CLI フラグ} > \text{環境変数 (TERMWAY\_*)} > \text{config.toml} > \text{デフォルト値}$$

### 2.3 `--query` による有効設定・参照元ダンプ
`termway --query`（`--config <PATH>` やその他 CLI フラグ併用可）実行時、従来の端末機能診断レポートに加えて解決済み全設定値とその参照元（`cli: --fps`, `env: TERMWAY_FPS`, `file: <path>`, `default`）一覧を出力する。

### 2.4 環境変数レイヤー（`TERMWAY_*`）の採否指針（2026-12-15 追記）
`config.toml` の導入によりユーザーの恒久的な個人設定は設定ファイルへ集約できるため、すべての新規オプションに機械的に `TERMWAY_*` 環境変数を追加する必要はない。新規・既存オプションにおける環境変数の採否は次の基準に従う：

1. **環境変数を設ける項目（コンテナ・スクリプト・運用切り分けで有用）**:
   - プロトコルや転送方式の強制（例: `TERMWAY_FORCE_PROTOCOL`, `TERMWAY_KITTY_JPEG`, `TERMWAY_KITTY_SHM`, `TERMWAY_KITTY_PLACEMENT_ID`）
   - Docker / CI / SSH 越しにファイルレスで注入・一時切替したい項目や低レベル診断スイッチ（例: `TERMWAY_GPU`, `TERMWAY_TRACE`, `TERMWAY_PROFILE`, `TERMWAY_PIPELINE`, `TERMWAY_JPEG_SIMD`）
   - セキュリティ機能のオプトアウト（例: `TERMWAY_NO_HOST_KEYRING`, `TERMWAY_NO_OSC52`, `TERMWAY_NO_POLKIT`）
2. **環境変数を設けず `CLI > config.toml > デフォルト` としてよい項目**:
   - 純粋な見た目・UI・個人の嗜好に関わる設定であり、`config.toml` での永続化と CLI での一時上書きで十分なもの。
   - ただし `config.toml` で `true` / `false` を切り替えられる bool 設定については、設定ファイルの値をコマンド単位で打ち消せるよう CLI に反対フラグ（例: `--no-<option>`）を用意することを推奨する。
3. **後方互換性**:
   - すでに公開済みの `TERMWAY_*` 環境変数は、既存スクリプト・コンテナ定義・運用手順との互換性を維持するため削除しない。

## 3. 検討した代替案 (Alternatives)
- **代替案 A: `serde` + `toml` クレートを導入する**
  - *不採用理由*: クレート依存ツリーとコンパイル時間・バイナリサイズが増加し、`cargo-deny` 監査対象と `--locked` 環境維持コストが増える。対象型はフラットなスカラー値のみであり、厳格な専用パーサ（約 250 行）の方がエラー位置報告と型検証を単純明快に実装できる。
- **代替案 B: 環境変数を CLI より優先する**
  - *不採用理由*: シェルプロファイル（`.bashrc` 等）で固定された `TERMWAY_*` 環境変数を一時的な `--fps 60` 等で上書きできなくなるため不可。

## 4. 結果と効果 (Consequences)
- 外部依存を増やすことなく `~/.config/termway/config.toml` および `--config <PATH>` が利用可能になり、CLI > 環境変数 > ファイル > デフォルトの優先順位が一貫して保証された。
- `--query` により、設定反映漏れや環境変数との競合を 1 コマンドで切り分けられる。
