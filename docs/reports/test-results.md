# テスト実行結果レポート (`termway`)

本レポートは、[../testing.md](../testing.md) に定義された全テストスイートの実行検証結果です。

## 計測・実行環境

| 項目 | 値 |
| :--- | :--- |
| 対象バージョン | `v0.32.0` |
| 実行日 | `2026-12-25` |
| 実行コマンド | `cargo test --release --locked` |
| 合計 | **283 passed / 0 failed / 1 ignored** |

## テストスイート別実行結果

| テストターゲット | 通過 (Passed) | 失敗 (Failed) | 除外 (Ignored) | 所要時間 |
| :--- | :---: | :---: | :---: | :---: |
| `src/lib.rs` (unittests) | 8 | 0 | 0 | 0.01s |
| `tests/integration_pipeline.rs` | 13 | 0 | 0 | 0.09s |
| `tests/perf_pipeline.rs` | 3 | 0 | 0 | 0.46s |
| `tests/perf_terminal_profiles.rs` | 2 | 0 | 0 | 5.34s |
| `tests/system_e2e_gui.rs` | 2 | 0 | 0 | 0.02s |
| `tests/unit_compositor.rs` | 72 | 0 | 0 | 0.49s |
| `tests/unit_config.rs` | 8 | 0 | 0 | 0.00s |
| `tests/unit_damage_tracker.rs` | 12 | 0 | 0 | 0.01s |
| `tests/unit_gpu_dmabuf.rs` | 9 | 0 | 0 | 0.01s |
| `tests/unit_jpeg_simd.rs` | 9 | 0 | 0 | 0.17s |
| `tests/unit_keyboard.rs` | 9 | 0 | 0 | 0.00s |
| `tests/unit_kitty_encoder.rs` | 28 | 0 | 0 | 0.08s |
| `tests/unit_kitty_partial_overlays.rs` | 27 | 0 | 1 | 46.17s |
| `tests/unit_pipeline.rs` | 10 | 0 | 0 | 0.32s |
| `tests/unit_secret_bridge.rs` | 10 | 0 | 0 | 0.60s |
| `tests/unit_session.rs` | 10 | 0 | 0 | 0.01s |
| `tests/unit_sgr_mouse.rs` | 7 | 0 | 0 | 0.00s |
| `tests/unit_sixel_encoder.rs` | 9 | 0 | 0 | 0.02s |
| `tests/unit_terminal.rs` | 19 | 0 | 0 | 0.00s |
| `tests/unit_trace.rs` | 10 | 0 | 0 | 0.00s |
| `tests/unit_vectored.rs` | 6 | 0 | 0 | 0.15s |
| **合計 (21 スイート)** | **283** | **0** | **1** | — |
