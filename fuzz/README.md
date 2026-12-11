# Termway Fuzzing Harnesses (`cargo-fuzz`)

`fuzz/` 配下には、外部入力（PTY `stdin`、エスケープ応答サニタイズ、D-Bus Secret Bridge メッセージ解析）を連続検証するためのスタンドアロン `cargo-fuzz` ワークスペースを配置しています。

## ターゲット一覧

- `sgr_mouse`: `SgrMouseParser::parse`（SGR 1006 / 1016h マウス入力）
- `keyboard_stdin`: `KeyboardParser::parse`（CSI u / SGR / UTF-8 キー入力）
- `terminal_query`: `sanitize_terminal_text` / `str_column_width` / `truncate_to_column_width`
- `dbus_message`: `secret_bridge::Message::decode` / `body_string_array` / `is_allowed_secret_call`

## 実行方法

```bash
cargo +nightly fuzz run sgr_mouse
cargo +nightly fuzz run keyboard_stdin
cargo +nightly fuzz run terminal_query
cargo +nightly fuzz run dbus_message
```
