# ディストリビューション配布・スタティックビルド手順 (`packaging/`)

本ディレクトリおよび `scripts/` には、`termway` を各 Linux ディストリビューションや glibc 非互換環境向けに配布するためのレシピとビルドスクリプトを収録しています。

## ランタイム依存関係（glibc 版）

`ldd ./target/release/termway` の実測結果に基づく最小ランタイム依存ライブラリは以下の 2 つのみです（`wayland-server` は純粋 Rust `wayland-backend` を使用しているためシステムライブラリ不要）：

- `libpixman-1.so.0` (`pixman`)
- `libxkbcommon.so.0` (`libxkbcommon`)
- 推奨（任意・外部プロセス）: `xwayland`、`dbus-daemon`、`policykit-1-gnome` / `lxpolkit`

---

## 1. musl スタティックビルド (`x86_64-unknown-linux-musl`)

古いディストリビューションや Alpine / コンテナ環境など glibc バージョン差異を吸収する自己完結バイナリを生成するには、Docker または Podman 経由で [`packaging/musl/Dockerfile`](musl/Dockerfile) を利用します（`pixman-static` + `libxkbcommon-static` を静的リンク）：

```bash
./scripts/build_musl_static.sh
```

成果物は `target/x86_64-unknown-linux-musl/release/termway` に出力されます。

---

## 2. Debian / Ubuntu (`.deb`)

ビルド済みバイナリから `.deb` パッケージおよび `.sha256` チェックサムを生成します：

```bash
cargo build --release --locked
./scripts/package_deb.sh target/release/termway v0.28.0 amd64 dist/
```

第 3 引数には `amd64` / `arm64`（または Rust ターゲットの `x86_64` / `aarch64`）を指定できます。

---

## 3. Fedora / RHEL (`.rpm`)

[`packaging/rpm/termway.spec`](rpm/termway.spec) を使用して SRPM / RPM をビルドできます：

```bash
rpmbuild -ba packaging/rpm/termway.spec
```

---

## 4. Arch Linux (AUR `PKGBUILD`)

[`packaging/aur/PKGBUILD`](aur/PKGBUILD) を作業ディレクトリにコピーして `makepkg` を実行します：

```bash
mkdir -p /tmp/termway-aur && cp packaging/aur/PKGBUILD /tmp/termway-aur/
cd /tmp/termway-aur && makepkg -si
```
