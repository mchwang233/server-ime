# server-ime

一个运行在 Linux 桌面（X11 + IBus）上的中文拼音输入法，全部在本机处理，不联网、不上传输入内容，
安装不需要 root。

A Chinese pinyin input method for Linux desktops (X11 + IBus). Everything runs locally: no
network, no cloud, no root needed to install.

## 功能

- 全拼整句输入：libime 解码（与 fcitx5 同一套引擎和语言模型），带下一个词的联想
- 中英混输：中文模式下直接打 `github`、`docker` 这类英文词
- 单按 Shift 或 `Ctrl+Space` 切换中英文
- 自然码双拼、模糊音、常见拼写纠错
- 个人词库：自定义短语；可选的输入学习（默认关闭，数据只存本机）
- 候选面板跟随光标，GTK 设置界面

## Rust 原生版

主线原生运行时位于 [rust/](rust/README.md)，可[下载 0.1.18-rust.6 预发布版](https://github.com/mchwang233/server-ime/releases/tag/v0.1.18-rust.6)。
输入法、候选窗、设置、个人词库、后台服务和 JSON Lines 入口均已迁到 Rust。
运行时使用现有拼音模型、GTK 3 和 IBus 原生库，不依赖 Python。当前验证平台为 Rocky Linux 9 x86_64 / X11。

~~~sh
./rust/build.sh --test
./rust/build.sh
./bin/server-ime decode nihao
./rust/build.sh --package
~~~

详见 [原生版安装、启动、配置和离线构建指南](rust/README.md)。安装默认使用独立程序目录，不自动替换日常输入法。
在 Rocky Linux 9.8 隔离桌面上，与 0.1.17 配对测试的 IBus 按键往返中位数从 12.83 毫秒降至 6.87 毫秒。
测试范围、候选对比和复现步骤见 [迁移验收报告](rust/PERFORMANCE.md)。
下文描述保留用于回归对照和旧发行版维护的 Python 与 Rust 混合版本。

## 旧版支持的系统

| 版本 | 系统 | 说明 |
| --- | --- | --- |
| 主版本 | glibc 2.34+（RHEL/Rocky/Alma 9、Fedora 35+、Ubuntu 22.04+） | 使用系统的 Python 3.9+ 与 PyGObject，IBus 1.5.25+ |
| EL8 版 | Rocky/Alma/RHEL 8 及更新 | 自带 Python 3.11，IBus 1.5.19+ |
| EL7 版 | CentOS/RHEL 7 及更新 | 自带 Python 3.11，IBus 1.5.17+ |

只在 X11 会话中验证过；Wayland 未验证。

## 安装

从 [Releases](https://github.com/mchwang233/server-ime/releases) 下载对应系统的安装包。

解压后运行 `install.sh`，三个版本的方法一样：

```sh
tar xzf server-ime-el9-<版本>.tar.gz      # 或 server-ime-el8-…、server-ime-el7-…
cd server-ime-el9-<版本>
./install.sh
```

`install.sh` 安装到 `~/.local/opt/server-ime`（个人数据在 `~/.local/share/server-ime`），
已装过的会就地升级，在图形桌面的终端里运行时会直接启动。

主版本（el9 包）用系统的 Python、PyGObject、IBus 和 GTK 3，装了 GNOME 桌面的系统都已自带；
缺少时 `install.sh` 会列出缺什么，由管理员装一次：
`sudo dnf install python3-gobject gtk3 ibus ibus-gtk3 dbus-daemon`。EL7 / EL8 版自带 Python，不需要这一步。

升级：下载新版本的包，同样解压后运行 `./install.sh`，它会先停掉正在运行的旧版本，装好后再启动新版本。
升级没成功时（比如包有问题），`install.sh` 会把原来的版本重新启动，什么都不改。
如果提示“版本已存在且内容不同”（已装的同版本文件被改过，或同一版本号的包重新发布过），
确认要用这个包覆盖时运行 `./install.sh --repair`，旧文件会移到 `~/.local/opt/server-ime/ime/backup`。

回滚、卸载、校验等其他操作见 [delivery/docs/使用指南.md](delivery/docs/使用指南.md)。

以后每次登录后，在图形桌面的终端里启动：

```sh
IBUS_ADDRESS=$(ibus address) ~/.local/opt/server-ime/bin/server-ime \
    --data-dir ~/.local/share/server-ime --state-dir ~/.cache/server-ime/run start
```

### 打开输入学习

学习功能默认关闭。打开后，从候选里选过的词，下次输入相同拼音时会排在前面。

```sh
~/.local/opt/server-ime/bin/server-ime --state-dir ~/.cache/server-ime/run settings        # 打开“个人输入学习”
~/.local/opt/server-ime/bin/server-ime --state-dir ~/.cache/server-ime/run learning-status # 查看是否开启、已学词数
```

## 从源码构建

每个 Release 都附有对应源码包 `*-sources.tar.gz`，内含该版本的项目源码和全部第三方上游源码。

- 主版本：`python3 delivery/bin/ime-build --version <版本>`，再用 `delivery/el9/ime-package-el9 --version <版本>` 打成带 `install.sh` 的包；详见 [delivery/docs/SOURCE-BUILD.md](delivery/docs/SOURCE-BUILD.md)。
  第三方源码与运行库的下载地址和校验和在 `engine/dependencies.json`、`engine/vendor.lock.json`。
- EL8 / EL7 版：在 `el8` / `el7` 分支的 `delivery/el8/README.md`、`delivery/el7/README.md`，用容器构建。

### 旧版 Python 与 Rust 混合加速及性能测试

全拼继续使用 libime 解码并提供模型排序。Rust 一次读取最多 200 个候选的文字、覆盖位置和读音，
过滤未转换的字母，按文字和输入覆盖范围去重，保留模型给出的先后顺序。混输时，Rust 计算拼音
切分边界、选择中英文组合、按词频挑选英文纠错候选，并将原文放在第一页之后。
Rust 也处理普通字符、数字选词、小键盘、回车和方向键翻页时的高亮位置。
焦点、隐私检查、快捷键和上屏仍由 Python 管理。切换到密码框时会清空候选。
双拼和不受 libime 支持的模糊音仍走 libpinyin。已安装的包无需 Rust 工具链。

普通全拼的读取和初筛在一次 Rust 调用中完成，批量返回候选、覆盖位置和排序索引。
遇到拼写纠正、简拼限制等需要调整覆盖位置的情况，会按实际输入重新筛选。
候选 ID 中的会话 UUID 改用无填充的 URL 安全 Base64 编码，保留全部 128 位。
面板把 ID 作为不透明字符串使用。使用自绘候选窗时，Rust 从最终排序的文本一次性生成
候选 ID 和 v1 候选数组的 JSON。光标移动和翻页只需更新状态元数据，仍发送完整快照。
每批候选随当前转换结果保存在内存中，失焦、进入隐私模式或清空输入时释放。
缓冲区不足时沿用 Python 编码。公开的 `snapshot()` 始终返回独立可修改的候选行。

源码本地运行可使用 Rust 1.85.1 和 Cargo，无第三方 crate。进入仓库根目录运行

```sh
cargo build --manifest-path engine/native/rust/Cargo.toml --release --offline --locked
python3 -B integration/tools/benchmark_typing.py --repeats 2
```

源码版自动加载 `engine/native/rust/target/release/libsime_candidates.so`。
统一打包时，有 Cargo 就会在独立目录编译，默认缺少工具链或构建失败时保留 Python 路径。
设置 `SERVER_IME_RUST=1` 要求编译或加载成功，设置 `SERVER_IME_RUST=0` 禁用加速。
运行时请在启动服务前设置，已运行的进程保持原配置。

基准使用临时空词库和默认设置，逐字符回放 200 条测试输入，计时从插入字符到候选状态编码为 JSON。
不含按键路由、IBus 传输、GTK 绘制或远程桌面延迟。独立进程中的 libime 排序可能波动，
工具另做一轮不计时的检查，让两条路径读取同一批原生候选，逐键对比排序、标注、
分段范围、学习单元和平台快照。通过 `--root` 可指定已解包的产品目录。

运行 `python3 -B integration/tools/benchmark_state.py --repeats 12` 可逐条核对状态快照，
并统计 JSON 字节数和模拟 D-Bus 消息大小。`key_to_signal_ms` 从处理按键计时到调用
`emit_signal`，包含候选生成和编码。`key_and_cursor_to_signal_ms` 还包括一次光标更新。
`publish_ms` 仅计最后的发布步骤。以上计时都不包含实际传输和面板处理。

桌面测试需要 Xvnc、dbus-run-session、IBus 和 GTK 3。工具创建临时用户目录和独立的
X11、D-Bus、IBus 会话。默认测试源码，传入 `--root` 可测试解包后的产品目录。

```sh
python3 -B integration/tools/benchmark_desktop.py --rust 1 --repeats 8
```

`ibus.key_roundtrip_ms` 计时从发出按键到收到 IBus 的同步回复。每个字母后单独上报光标，
每串输入结束后检查面板版本和候选。另用预生成快照测量 GTK 输入刷新与仅移动光标的耗时。
`render` 只计同步调用，`render_plus_ready_events` 还处理已就绪的 GTK 事件。
各项独立计时，不能相加推算实际显示延迟。测试不含等待屏幕绘制或远程桌面传输。

## 目录

| 目录 | 内容 |
| --- | --- |
| `engine/` | 拼音转换引擎（libpinyin、libime 绑定，Rust 候选读取与切分，候选与学习逻辑） |
| `lexicon/` | 词库格式、个人词库存储 |
| `platform/` | IBus 适配层 |
| `interface/` | 候选面板与设置界面（GTK 3） |
| `integration/` | 产品装配、`server-ime` 入口与进程管理 |
| `delivery/` | 构建、安装包、安装工具、发布文档 |

## 测试

```sh
for t in engine/tests/test_*.py; do python3 "$t"; done
python3 -m unittest discover -s platform/tests
python3 platform/tools/run_checks.py      # 需要 Xvnc、dbus-daemon、ibus-daemon：在隔离的显示和总线上测试
```

## 许可

GPL-3.0-or-later，见 [LICENSE](LICENSE)。`platform/` 为 MIT。
随包的第三方组件、数据及其许可见 [delivery/docs/licenses.md](delivery/docs/licenses.md)；
其中英文词表 `engine/data/english-v1.txt` 派生自 FrequencyWords（CC-BY-SA-4.0）。
