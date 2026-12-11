# Architecture Decision Records (ADR)

本ディレクトリは、`termway` における重要なアーキテクチャ上の設計決定（Architecture Decision Records: ADR）を記録・管理する場所です。

各決定の背景（Context）、採択された方針（Decision）、検討された代替案（Alternatives）、およびトレードオフ・背反（Consequences）を明確に記録することで、設計の意図と将来の拡張方針を透明化します。

---

## 一覧

| ADR 番号 | タイトル | ステータス | 日付 |
| :--- | :--- | :--- | :--- |
| [ADR-0001](0001-hybrid-dbus-session-routing.md) | ハイブリッド D-Bus セッションルーティングと Snap アプリケーション対応 | Accepted | 2026-10-09 |
| [ADR-0002](0002-fixed-image-id-partial-placement.md) | 固定画像IDによる部分画面転送アーキテクチャと端末エミュレータ保護 | Accepted | 2026-10-18 |
| [ADR-0003](0003-zero-allocation-time-line-tracer.md) | ゼロアロケーション・タイムライン・トレーサ（Perfetto 対応） | Accepted | 2026-11-02 |
| [ADR-0004](0004-wayland-pointer-frame-separation-and-horizontal-scroll.md) | Wayland ポインタフレーム分離と水平スクロール対応による GTK/Tauri 互換性確保 | Accepted | 2026-11-09 |
| [ADR-0005](0005-double-buffering-simd-jpeg-and-vectored-io.md) | 完全非同期パイプライン・SIMD JPEG・ベクタード I/O による描画スループット最適化 | Accepted | 2026-11-09 |
| [ADR-0006](0006-multiple-disjoint-partial-overlays.md) | 複数の互いに素な部分オーバーレイ（最大 8 個）による Kitty 差分転送の帯域削減 | Accepted | 2026-12-07 |

---

## 計画済み（未作成）

[ロードマップ](../roadmap.md#16-次期ロードマップv0260-計画未着手) の実施に伴い、以下の ADR 起案が確定しています。着手時に `NNNN-<title>.md` を作成し、上記一覧へ移動してください。

| ADR 番号 | タイトル（予定） | 決定事項 | 対象フェーズ | 予定ステータス |
| :--- | :--- | :--- | :--- | :--- |
| ADR-0007 | クリップボード・シークレット中継の信頼境界既定値 | `v0.23.0` で導入した OSC 52 / Secret Service ブリッジの既定有効＋opt-out（`--no-osc52` / `--no-host-keyring` / `--no-polkit`）方針と上限値の成文化 | フェーズ 30 | Proposed |
| ADR-0008 | 設定読込の優先順位階層（CLI > 環境変数 > `config.toml`） | 設定ファイル形式・既定パス・検証規則・`--query` 設定ダンプ仕様 | フェーズ 35 | Proposed |
