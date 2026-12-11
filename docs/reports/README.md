# 計測・検証レポート一覧 (`termway`)

定量ベンチマーク評価およびテスト実行結果レポートの索引です。

| レポート | 内容 | 対象時期 |
| :--- | :--- | :--- |
| [test-results.md](test-results.md) | `cargo test --release --locked` 全 18 スイート（167 テスト + 1 ignored）の実行結果レポート | `v0.26.0` |
| [パイプライン最適化 計測・検証結果報告書 (M1〜M3)](../design/pipeline/04-results.md) | `writev` ベクタード I/O・AVX2/NEON SIMD JPEG（3.29x 高速化）・Double-Buffering 並列性の定量実測値および `PIP-001`〜`PIP-005` 検証結果 | `v0.20.0` |
