# 原生发行包的第三方源码

离线源码包已包含下列文件。通过 Git 工作树重新打包时，将文件保存到 `rust/upstream.sha256` 中的相对路径，然后在仓库根目录执行 `sha256sum -c rust/upstream.sha256`。仅运行应用和构建 Rust 可执行文件时无需这些上游归档。

- [libime 1.1.11](https://download.fcitx-im.org/fcitx5/libime/libime-1.1.11.tar.zst)
- [libime 1.1.17 词典和语言模型数据](https://download.fcitx-im.org/fcitx5/libime/libime-1.1.17_dict.tar.zst)
- [fcitx5 5.1.12](https://download.fcitx-im.org/fcitx5/fcitx5/fcitx5-5.1.12.tar.zst)
- [fmt 10.2.1](https://codeload.github.com/fmtlib/fmt/tar.gz/refs/tags/10.2.1)，保存为 fmt-10.2.1.tar.gz
- libpinyin、glib2、libdb 和 pcre 的来源见 `engine/dependencies.json` 和 `engine/vendor.lock.json`。

各版本的使用方式见 `engine/vendor/libime/README.md` 和 `delivery/docs/licenses.md`。Cargo 依赖版本由 `rust/Cargo.lock` 固定，打包时通过 cargo vendor 提供源码。
