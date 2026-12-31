# テスト実行結果レポート (`termway`)

本レポートは、[../testing.md](../testing.md) に定義された全テストスイートの実行検証結果です。

## 計測・実行環境

| 項目 | 値 |
| :--- | :--- |
| 対象バージョン | `v0.32.2` |
| 実行日 | `2026-12-31` |
| 実行コマンド | `cargo test --release --locked` |
| 合計 | **288 passed / 0 failed / 1 ignored** |

## テストスイート別実行結果

| テストターゲット | 通過 (Passed) | 失敗 (Failed) | 除外 (Ignored) | 所要時間 |
| :--- | :---: | :---: | :---: | :---: |
| `src/lib.rs` (unittests) | 8 | 0 | 0 | 0.02s |
| `tests/integration_pipeline.rs` | 13 | 0 | 0 | 0.18s |
| `tests/perf_pipeline.rs` | 3 | 0 | 0 | 0.50s |
| `tests/perf_terminal_profiles.rs` | 2 | 0 | 0 | 5.27s |
| `tests/system_e2e_gui.rs` | 2 | 0 | 0 | 0.01s |
| `tests/unit_compositor.rs` | 72 | 0 | 0 | 0.54s |
| `tests/unit_config.rs` | 8 | 0 | 0 | 0.00s |
| `tests/unit_damage_tracker.rs` | 12 | 0 | 0 | 0.01s |
| `tests/unit_gpu_dmabuf.rs` | 9 | 0 | 0 | 0.01s |
| `tests/unit_jpeg_simd.rs` | 9 | 0 | 0 | 0.19s |
| `tests/unit_keyboard.rs` | 14 | 0 | 0 | 0.00s |
| `tests/unit_kitty_encoder.rs` | 28 | 0 | 0 | 0.08s |
| `tests/unit_kitty_partial_overlays.rs` | 27 | 0 | 1 | 49.54s |
| `tests/unit_pipeline.rs` | 10 | 0 | 0 | 0.33s |
| `tests/unit_secret_bridge.rs` | 10 | 0 | 0 | 0.60s |
| `tests/unit_session.rs` | 10 | 0 | 0 | 0.15s |
| `tests/unit_sgr_mouse.rs` | 7 | 0 | 0 | 0.00s |
| `tests/unit_sixel_encoder.rs` | 9 | 0 | 0 | 0.03s |
| `tests/unit_terminal.rs` | 19 | 0 | 0 | 0.00s |
| `tests/unit_trace.rs` | 10 | 0 | 0 | 0.00s |
| `tests/unit_vectored.rs` | 6 | 0 | 0 | 0.15s |
| **合計 (21 スイート)** | **288** | **0** | **1** | — |
