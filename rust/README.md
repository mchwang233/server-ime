# Server IME Rust 原生版

版本 0.1.18-rust.6。目标平台为 EL9 x86_64 的 X11 桌面。输入服务、按键状态、候选面板、设置、词库、JSON Lines 引擎、进程监管和命令行都由 Rust 实现。运行时保留 GTK 3、IBus、GLib、libime、libpinyin 和已有的 libime C++ 接口库，无需安装 Python、PyGObject、Cargo 或 Rust 编译器。输入内容在本机处理。

## 安装与启动

解压后在包含 install.sh 的目录中运行以下命令。安装只写入新版本目录和程序链接，不启动服务或接管桌面。可以通过 PREFIX 指定其他空目录。

~~~sh
./install.sh
./install.sh --verify
ime="$HOME/.local/opt/server-ime-rust/bin/server-ime"
"$ime" --version
"$ime" decode nihao
~~~

需要本机已有 GTK 3、IBus、ibus-gtk3、dbus-daemon、Boost iostreams、libzstd 和相应的系统运行库。模型与拼音库包含在包中。

在图形桌面测试时，可使用独立配置、词库和受管 IBus 会话。只有通过 exec 启动的程序才会使用这个会话。

~~~sh
export SERVER_IME_DATA="$HOME/.local/share/server-ime-rust"
export SERVER_IME_CONFIG="$HOME/.config/server-ime-rust/settings.json"
"$ime" start --managed-ibus
"$ime" status
"$ime" exec -- gedit
"$ime" settings
"$ime" stop
~~~

将 gedit 换成已安装且支持 IBus 的应用。若要使用现有 IBus，先停止其他版本，再在有 DISPLAY 和 DBUS_SESSION_BUS_ADDRESS 的桌面终端运行下列命令。非托管模式保留原有系统托盘设置，部分桌面可能显示两个图标。

~~~sh
IBUS_ADDRESS="$(ibus address)" "$ime" start
~~~

直接运行时，默认目录与旧版一致，配置来自 XDG_CONFIG_HOME 下的 server-ime/settings.json，个人数据位于 XDG_DATA_HOME 下的 server-ime，控制文件位于数据目录的 run。也可以在子命令前传入 --config、--data-dir 和 --state-dir。不要让两个版本同时修改同一份个人数据。个人学习默认关闭，开启后在设置窗口保存。密码框和 PIN 框直通，不保留候选。敏感上下文禁用个人词典和学习。

## 接口与维护

~~~sh
"$ime" config get
"$ime" learning-status
"$ime" lexicon verify
"$ime" lexicon export --out ./words-backup.json
"$ime" lexicon import ./words-backup.json --dry-run
"$ime" reload-lexicon
"$ime" engine --capabilities
printf '%s\n' '{"api_version":"1.0","op":"create","args":{"session_id":"demo"}}' \
  '{"api_version":"1.0","op":"set_composition","session_id":"demo","args":{"text":"woyongdockerbushu"}}' | "$ime" engine
~~~

配置文件可通过 `config apply FILE` 在线更新。`config reset` 恢复默认设置。首次离线管理个人词库时先运行 `lexicon init`，已创建的个人词库可用下面的命令维护。修改词库后用 `reload-lexicon` 刷新正在运行的服务。

~~~sh
"$ime" lexicon status
"$ime" lexicon backup --label before-upgrade
"$ime" lexicon backups list
"$ime" lexicon phrase add 星河 "xing'he"
"$ime" lexicon words
"$ime" lexicon native build --probe 3
"$ime" lexicon engine-probe xinghe
"$ime" lexicon eval --out ./eval.json
~~~

恢复时用 `lexicon backups restore ID`，恢复前会自动备份。加 `--rebuild` 可同时重建 libpinyin 个人表。日常桌面输入直接读取个人词库，只有依赖旧表的工具才需要重建。`lexicon repair` 只做检查，`lexicon repair --yes` 仅修复可推导的计数和摘要。词库 `eval` 沿用纯拼音评测口径，混输案例需通过 `set_composition` 评测。

JSON Lines 客户端也可直接调用 bin/server-ime-engine。独立运行时默认不访问个人词库。显式传 `--user-data-dir` 指向 learning 目录可使用个人词库。另有 `--user-dir` 读取可信的旧 libpinyin 表，仅在私有临时目录处理快照，敏感上下文使用独立公共模型。通过 `engine --help` 查看自定义模型选项。指定的运行库目录必须可信。libpinyin 使用空用户目录时可能在标准错误流输出 `open  failed.`，JSON Lines 响应仅写入标准输出。

候选窗与引擎共享一个 service 进程。管理脚本应以当前 `status` 输出为准，Python 导入接口仅保留在旧版源码。原生版使用独立的安装目录，旧版部署工具不管理这里的版本。

## 从源码构建

源码包包含 Cargo.lock、Rust 依赖源码、词库及运行库。进入源码根目录，以 Rust 1.85.1 和本机 C 链接器执行以下命令。解包后的源码默认离线构建。直接使用 Git 工作树时，首次构建由 Cargo 按锁文件获取依赖。

~~~sh
./rust/build.sh --test
./rust/build.sh
./rust/target/release/server-ime decode woyongdockerbushu
./rust/build.sh --package
~~~

原生安装包和源码包分别生成在 delivery/build/rust-preview6/el9 和 dist。Git 工作树内打包需要提前备好 engine/vendor 下的第三方源码归档，清单见 engine/dependencies.json 和 engine/vendor.lock.json。随附的离线源码包已包含这些文件。入口检查可执行文件所在目录及祖先目录下的 engine/vendor，移动安装时请保留整个目录。运行库说明见 engine/vendor/libime/README.md 和各库的 licenses 目录。Rust 依赖许可位于安装目录的 licenses 中。
