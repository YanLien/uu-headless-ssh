# uu-headless

连接固定为 **本机 → UU → 目标设备**。一条连接下可以建立多个 session，每个 session 再管理多个独立终端。每个目标保存它自己的 UU 设备 ID。

**控制端已实现 macOS 和 Linux，Windows 控制端尚未适配。** 两种控制端沿用同一套命令，选择提供 UU 终端能力的被控设备；Linux 直接目标使用其自己的 UU 设备 ID。

通用连接命令是 `uu connect [TARGET]`。`TARGET` 可以是 `uu devices` 列出的设备 ID，或 `uu targets` 列出的本地别名。

```sh
uu devices                   # 查看账号中的设备 ID
uu connect DEVICE_ID         # 将 DEVICE_ID 换成实际 ID
```

在交互终端运行 `uu connect`，使用 ↑↓ 或数字选择设备，按回车确认。按 `/` 搜索名称、[本地别名](#保存目标别名)或设备 ID，按 Ctrl+U 清除搜索。按 R 刷新，按 Q 取消。列表用 `*` 标注默认项。查询失败时仍可选择本地目标。

```sh
uu connect                   # 选择并保持连接
uu shell                     # 创建或接回 default/main
```

接入后按 Ctrl+] 分离，再运行 `uu shell` 接回。输入 `exit` 结束远端 Shell。要接入其他已创建的终端，可运行 `uu terminal attach dev main`。

同一设备上的 `uu shell` 共用 `default/main`。已有窗口接入时，先在该窗口按 Ctrl+]，再从另一个窗口接回。需要并行工作时，用 `uu terminal new default --name logs` 另建终端。升级后如果提示后台缺少功能，先分离各窗口，再执行 `uu disconnect` 和 `uu connect`。

`uu connect office` 直接连接指定目标。脚本和 `--json` 调用跳过选择界面。其他支持省略目标的命令优先使用当前显式保持的连接，其次使用配置的 `default` 或唯一目标。显式别名和 ID 优先级最高。临时任务不会切换当前设备。

## 退出与清理

按需要选择一项操作。分离后可从本机命令行执行下列命令。

| 目的 | 操作 |
| --- | --- |
| 查看当前设备及保留终端 | `uu status`、`uu sessions`、`uu terminal list default` |
| 只断开空闲连接，保留远端任务 | `uu disconnect` |
| 结束 default 组里的 main | `uu terminal close default main` |
| 结束整个组中的所有终端并删除分组 | `uu session close default` |
| 检查意外中断留下的本地记录 | `uu cleanup --list` |
| 连接设备，核对归属并清理可确认的临时终端 | `uu cleanup` |

已断开连接且有多台设备时请明确指定目标，例如 `uu cleanup office --list`。保留终端由 `terminal close` 或 `session close` 管理。

统一层次：**目标 → UU 连接 → 多个 session → 每个 session 下多个终端**。session 是有名称的管理分组；终端才是实际运行 PowerShell / Shell 的环境。传输通道由后台管理。详细定义见[设计文档](DESIGN.md#统一术语)。

完整设计见 [DESIGN.md](DESIGN.md)。

## 安装与设备发现

macOS 需要安装并登录网易 UU 远程，主程序需在后台运行以提供官方连接状态查询。只有守护进程运行时，新连接会被保护检查拒绝；可用 `open -g -j -a /Applications/UURemote.app` 隐藏启动主程序，无需操作屏幕。两种控制端构建均需要 Rust / Cargo、Python 3.9+、Git 和 C 编译工具链；macOS 还需要 Swift / Xcode Command Line Tools。文本模式构建不需要 X11、GTK 或显示服务。

```sh
git clone https://github.com/YanLien/uu-headless-ssh.git
cd uu-headless-ssh
python3 scripts/build.py --install
```

默认构建 release 优化版本，在 `~/.local/bin/uu` 安装短入口。该目录需要在 `PATH` 中。已有同名第三方命令时安装会停止，不替换它；也可以直接用仓库内 `./bin/uu`。

macOS 默认复用官方 App 的本机登录；`uu login` 会只读检查该登录是否可用。Linux 可在自己的交互终端运行 `uu login`，用 UU 手机 App 扫码并确认，凭据仅保存到本机私有登录文件。程序不打开图形窗口、不探测屏幕，也不向重定向输出展示登录码。Linux 默认读取 `$XDG_CONFIG_HOME/uuremote/config.json`，未设置 XDG 路径时读取 `~/.config/uuremote/config.json`。已有兼容客户端的本机登录可直接复用；目标别名的 `config.json` 与登录文件用途不同。

也可以用 `UU_HEADLESS_AUTH_CONFIG=/path/to/auth.json` 指向本机现有登录。文件必须属于当前用户、不可为符号链接、权限为 `600`，包含 `user_id`、`device_id`、`client_id`、`token`、`csrf` 字符串，`system_id` 可缺省。程序只读取，不复制凭据，也不输出令牌。

```sh
uu devices
uu devices --json
```

设备 ID 来自已登录 UU 账号的设备列表，显示在 `DEVICE ID` 列。设备 ID、session 分组名称、终端 ID 是不同的选择条件。查询只使用只读设备 API，不建立远控连接、加入房间或创建 PowerShell。输出不包含登录令牌。

拿到 ID 后直接连接：

```sh
uu connect DEVICE_ID
```

设备需在线并提供 UU 终端服务。`connect` 只建立连接，之后由 `terminal new` 创建终端。Windows 默认创建 PowerShell；Linux 需运行支持 UU 终端协议的被控端，例如本项目上游的非官方 Linux 被控端，创建终端时使用其默认 Shell。直接 Linux 链路尚未在用户设备上验证。

## 无本地终端的命令执行

Codex、脚本和 CI 可以使用 `exec`，本机不需要分配 PTY，也不操作屏幕：

```sh
uu exec office --command 'Get-Date' --json
uu exec office --timeout 30 -- cmd /d /c ver
printf 'uname -s; exit 7\n' | uu exec lab --stdin --json
```

`-- PROGRAM ARGS...` 保留各参数，`--command SCRIPT` 使用目标 Shell，`--stdin` 从管道读取脚本（默认输入方式）。交互终端中请显式传 `--command`。可用 `--cwd PATH` 设置工作目录；Shell 默认从远端识别，必要时指定 `--shell sh|powershell|pwsh|cmd`。

默认超时 60 秒，`--timeout` 范围为 1–86400 秒。远端正常完成时保留 0–255 退出码，超时为 124，收到 SIGINT / SIGTERM / SIGHUP 后取消为 130。只有会话清理确认后才返回成功；清理未确认时退出 1，并在 JSON 中标记 `cleanup_confirmed:false`。创建前失败的 `exit_code` 为 `null`。

在 Windows 上调用 SSH 等原生程序时，用 `--` 直接传入程序和参数。最后一个参数是服务器 Shell 执行的完整命令。这样能保留命令中的双引号和空格。`--command` 和 `--stdin` 使用所选 Shell 自己的语法与原生参数传递规则。

```sh
uu exec office --json -- ssh.exe -T -o BatchMode=yes my-server 'printf "%s\n" "two  spaces"'
```

Windows 执行结果标为 `output_kind: "separate_pipes"`。普通模式将子进程的 stdout 和 stderr 原样写入对应的本地流。JSON 提供 `stdout`、`stderr` 两个 UTF-8 文本字段，二进制数据或其他编码请读取 `stdout_base64`、`stderr_base64`。兼容字段 `output` 和 `terminal_output_base64` 按控制端收到的数据块顺序合并，`output` 将 CRLF 转为 LF。两个流之间的先后顺序取决于管道读取时机。

POSIX Shell 的结果标为 `output_kind: "merged_terminal"`，`output` 提供去掉终端转义的合并文本，`terminal_output_base64` 保留合并流原始字节。

JSON 同时返回 `exit_code`、`timed_out`、`cancelled`、`output_truncated`、`cleanup_confirmed` 和本次 `session_id`。输出上限按两个流的合计字节数计算，默认为 1 MiB，可用 `--output-limit` 设置 1 KiB–16 MiB。超限时取消并清理。连续执行多条命令时可先用 `uu connect office` 保持连接，完成后运行 `uu disconnect office`。

管道脚本最多 64 KiB（UTF-8），参数内脚本 / argv 总计最多 16 KiB，较大脚本请用 `--stdin`。脚本和中间编码仅在内存与终端协议中传递，不另存脚本文件。每次执行创建自己的临时会话，完成、超时或取消均等待远端清理；已有附件会话受到原来的保护。

## 文件上传下载

目录查询和单文件传输复用同一个 UU 后台，不创建终端，也不额外加入信令房间：

```sh
uu ls office 'C:\Windows\Temp' --json
uu put office ./archive.tar 'C:\Users\Public\Downloads\archive.tar'
uu get office 'C:\Users\Public\Downloads\archive.tar' ./download.tar
uu rm office 'C:\Users\Public\Downloads\archive.tar'
uu put lab ./archive.tar /home/user/archive.tar
```

这些命令都要求明确的目标与路径，支持 `--json` 和 `--timeout SECONDS`（默认 300 秒）。带空格的路径加引号；`--` 后的路径按原样处理。当前 `put` / `get` / `rm` 限定单文件，`rm` 不递归删除目录；目标需要提供 UU 文件协议。

文件权限由远端 UU 文件服务决定；在目标 Shell 中操作该文件还需要对应用户有权限。

已有目标拒绝覆盖。下载在同目录的私有暂存位置接收，完成后独占发布；其他进程在传输期间新建的目标文件也会保留。上传先查询远端目录，发现同名文件即拒绝；远端协议缺少原子独占创建，因此远端的同时写入仍存在竞态。

SIGINT / SIGTERM / SIGHUP 或超时会取消所属传输并等待清理确认，退出码分别为 130 / 124。JSON 包含 `ok`、`cancelled`、`timed_out`、`cleanup_confirmed`、`entries` 和 `error`。取消未获确认时退出 1，文件传输停止接受新任务，需结束空闲连接后重连。每个连接串行处理文件任务，另一个文件任务立即收到忙碌提示；终端可以同时使用。

## 本机连接状态

```sh
uu status office --json
uu connections --json
```

`status` 返回指定目标使用的本机连接快照，`connections` 枚举本用户的后台。两者不读取登录、不加入信令房间、不新建 Shell，不创建运行目录或锁文件，也不会通过持续轮询延长空闲连接寿命。

快照包含 `state`、`uptime_seconds`、`local_clients`、`sessions`、`terminal_sessions`、`cleanup_records`、`orphan_records` 与文件传输状态。`sessions` 是命名分组，`terminal_sessions` 是兼容保留的活跃终端与清理字段；`explicit_connection` 表示显式保持连接。数据只包含身份、数量和状态，不包含命令、输出或登录信息。`local_clients` 是当前本地请求数，不等于分组或终端数。`wire_session_id` 是内部传输编号，新接口操作终端使用 `terminal_id`。

`stopped` 表示未发现可用后台，`starting_or_closing` 表示设备锁占用但 socket 尚不可用，`running_status_unavailable` 表示后台仍持锁但无法取得兼容快照。遗留 socket 单独标记 `stale_socket`，查询不删除它。`uu connections` 将无法检查的条目标记为 `inspection_failed`，其他设备照常显示。存在异常条目且无法确认当前连接时，请显式指定目标。旧后台不支持新操作时会在创建任务前拒绝，提示先结束本地任务并断开空闲连接。

## 保存目标别名

复制模板并填写设备 ID：

```sh
cp config.example.json config.json
```

```json
{
  "version": 2,
  "default": "office",
  "targets": {
    "office": { "device_id": "YOUR_UU_DEVICE_ID" }
  }
}
```

```sh
uu targets
uu connect office
uu connect                 # 回车选择默认目标
```

`--config PATH` 或 `UU_HEADLESS_CONFIG` 可以指定其他配置位置。默认读取安装目录中的 `config.json`，从其他工作目录或短命令符号链接启动时也使用同一份配置。

多台设备分别使用自己的 UU 设备 ID。别名由你命名，例如 `office` 和 `lab`。

```json
{
  "version": 2,
  "default": "office",
  "targets": {
    "office": { "device_id": "OFFICE_DEVICE_ID" },
    "lab": { "device_id": "LAB_DEVICE_ID" }
  }
}
```

```sh
uu connect lab
```

每个目标需在账号中上线并提供 UU 终端服务。目标配置仅接受 `device_id`。旧平面配置的 `uu_device_id` 沿用历史别名 `windows`，其他 SSH 字段不生成目标。`connect.py` 转发到直接连接，`--check` 转发到终端服务检查。

## 多 session 与终端管理

`connect` 建立并复用到目标的连接，不创建 Shell；`session` 管理命名分组；`terminal` 管理各组内的 PowerShell / Shell。新建 session 不会创建终端，一个 session 可以有零个、一个或多个终端。

```sh
uu connect office
uu session new office dev
uu session new office build
uu terminal new office dev api         # dev/api，独立的 Shell
uu terminal new office dev logs        # dev/logs
uu terminal new office build api       # build/api，与 dev/api 不同
uu sessions office                     # 列出 dev / build 及各自的终端数
uu terminal list office dev            # 只看 dev 的终端
uu terminal attach office dev api       # 也可把 api 换成数字终端 ID
uu terminal close office dev logs  # 只结束指定终端
uu session close office dev            # 结束 dev 及其全部终端，保留 build
uu disconnect office                   # 关闭空闲连接，保留其他 session 和终端
```

分组由当前控制端保存，按目标、账号和控制端身份隔离，断开连接或重启后台不会丢失。它们不会自动同步到另一台控制端；UU App 本身仍显示各个真实终端。工具不会把已有的、未分组终端自动归入某个 session。

终端按 **目标 / session 名称 / terminal 名称或数字 ID** 定位，例如 `office / dev / api`。`terminal list` 同时显示 `NAME` 与 `TERMINAL ID`；`dev/api` 和 `build/api` 可以同时存在，同一 session 内名称必须唯一。终端名称不能是纯数字，数字选择器始终表示 ID。

`terminal new office dev api` 创建保留终端，并显示名称、ID 和完整的 `uu terminal attach office dev api` 命令。只新建，不自动进入；`terminal attach` 才是接入操作。省略名字会分配 `terminal-数字ID` 形式的名称，原有数字 ID 标准输出保持兼容，名称和接入提示写到标准错误；脚本推荐 `--json`，结果包含 `session`、`name`、`terminal_id`。

已有旧终端不必删除重建：第一次由新后台读取旧记录时，补上自动名称并保留原 ID 和创建时间。数字 ID 的接入与关闭方式继续支持。名称仍保存在当前控制端的分组元数据中，不会重命名 UU App 的原生终端。

使用当前设备时也可用 `uu session new dev`、`uu terminal new dev --name api` 和 `uu terminal attach dev api`。一次关闭多个终端时请明确指定设备。

`uu shell` 和新版后台的交互式 `terminal attach` 遇到连接中断时，分别延迟 1、2、4 秒尝试重新接入。每次重新核对设备、分组 ID、终端 ID 和创建时间。终端已结束或身份变化时停止。已发送的按键和命令不会重放。

按 **Ctrl+]** 或关闭本地窗口只分离，远端程序继续运行；Shell 内输入 `exit` 会结束该终端。单独关闭终端不会删除所属 session。

在 Mac 上接入终端后，拖选文字并按 **⌘C** 复制，在需要输入的终端按 **⌘V** 粘贴。**Ctrl+C** 发给远端程序。macOS 默认把鼠标拖选留给本机终端。使用需要鼠标交互的远端应用时，可在接入时运行 `UU_TERMINAL_MOUSE=remote uu terminal attach office dev api`。Linux 控制端用 `UU_TERMINAL_MOUSE=local` 开启本地拖选。

`session close` 只处理该组登记的终端：核对远端 ID 和创建时间后逐个关闭，已消失或编号被复用的记录只解除关联，不结束替代进程。关闭组内正在接入的终端会让对应本地客户端退出，其他组的客户端继续工作。中途失败保留未完成的分组记录，可以核对后重试。

**错误码 2007 表示 UU 拒绝了旧版客户端。** 官方应用和 uu-headless 使用各自的协议客户端。更新本项目后，在项目根目录运行 `python3 scripts/build.py --install` 重建内置后端，再用 `uu check` 验证默认目标。启动器收到版本拒绝后立即返回。构建脚本会将旧版上游源码及其中的本地改动保存在 `.build/previous-*/upstream`。

显式 `connect` 会保持空闲连接，直到 `disconnect` 或传输失效。其他命令隐式建立的连接仍在最后一个客户端离开后空闲约 10 秒退出。`disconnect` 有活跃客户端时拒绝执行；它不删除保留的 session 或终端。

同一目标的终端复用一个信令连接和 WebRTC peer，各自使用不同传输编号。远端稳定终端 ID 和传输编号分开维护；旧被控端如果仍返回共享编号 `0`，继续拒绝第二个活跃终端，避免混流。详细协议和验证范围见[会话与终端说明](docs/terminal-multiplexing.md)。

旧 `new / attach / close / list / terminal` 平面入口保留兼容，操作未分组的终端；旧 JSON 中的 `session_id` 对应远端终端 ID。`uu sessions` 现在列出命名分组，旧原生终端清单可用 `uu list --device DEVICE_ID` 查看。推荐新脚本使用分层命令。

## 异常中断后的恢复清理

新建远端终端前持久保存清理意图，确认稳定终端 ID 和创建时间后补全记录。临时终端正常清理，或保留终端完成交付后解除对应责任。后台崩溃或机器重启后，未完成的记录仍会保留；下一次新建终端之前自动核对并补清匹配残留。`connect`、`sessions` 和直接目标的 `check` 不触发这轮自动删除。

```sh
uu cleanup office --list             # 离线查看本地记录，不登录、不连接 UU
uu cleanup office                    # 连接后核对并补清，输出 JSON
uu cleanup office --forget RECORD_ID # 仅忘记指定本地记录，不删除远端会话
```

恢复清理核对原账号和控制端身份、目标设备、会话 ID 与正值创建时间。一般目标只自动结束已分离（`detached`）的匹配会话。原生 Windows 在控制端断开后仍把 Shell 标为 `running`：本版会在初次确认新会话归属时，根据已验证的 Windows 清单形状记录 `windows_ephemeral` 策略。旧后台退出后，恢复会再次核对身份，并间隔 250 毫秒查询两次 `last_active_ms`；活动未变化才结束该临时会话。当前后台自己的记录不会被这轮恢复处理。

已消失的会话清除本地记录；ID 被复用时结束旧记录、保留新会话。缺少创建时间、OPEN 未确认、身份不符、活动变化或状态信息不足时保留会话，在 `pending` 中返回固定原因。尚有待核对记录时 `cleanup` 返回非零退出码。一次核对最长约 8 秒，超时保留记录供后续重试。旧版记录没有 Windows 临时策略时，继续按 `detached` 规则处理，不追认新的删除权限。

`attach` 明确接回已有任务时，会在接入确认后解除该会话的自动删除责任；退出仍只分离。手动 `cleanup` 在有本地终端、握手或清理任务时拒绝运行。先核对并处理远端会话，再使用 `--forget` 忘记无法确认的记录；该操作要求共享后台已停止，仅移除选定的本地记录。

记录仅含身份指纹、会话编号、时间与固定恢复策略，不含命令、Shell 路径、终端输出或令牌。macOS 默认保存在 `~/Library/Application Support/uu-headless/cleanup`，Linux 保存在 `$XDG_STATE_HOME/uu-headless/cleanup` 或 `~/.local/state/uu-headless/cleanup`；可用绝对路径 `UU_HEADLESS_STATE_DIR` 指定应用状态目录。目录为 `700`，文件为 `600`，使用文件锁、原子替换和同步落盘。离线列表也可能包含仍在使用的记录，`remote_checked:false` 表示尚未核对远端状态。

升级前创建的会话没有这些归属记录，需用 `sessions` 核对后明确 `close`；程序不会追认历史会话。运行中的旧后台沿用旧行为，最后窗口退出、空闲后台结束后，后续连接才使用新版记录机制。恢复清理通过本工具原有 UU 连接工作，不安装常驻恢复服务。

## 连接检查与共存限制

```sh
uu check office
uu check lab
```

检查输出 JSON，查询所选 UU 设备的终端服务与会话清单，不创建远端 Shell，`kind` 为 `terminal-service`。

同一设备的本地客户端共享连接，终端并发能力取决于被控端地址适配。跨设备并发尚未验证，程序保留本机身份连接锁，阻止未经验证的竞争后台启动。macOS 上官方 UU 已有远控或无法确认其连接状态时，不会另启后台。Linux 上发现同用户的其他 `uuremote-server` / `uuremote-viewer` 进程时拒绝新建后台，避免复用其登录身份造成冲突；同一设备的现有共享后台可以继续复用。设备发现命令仍可独立查询。

## 实现与验证

| 代码 | 作用 |
| --- | --- |
| `src/cli.rs`、`src/config.rs` | 公共命令、直接目标解析 |
| `src/broker.rs` | 共享后台、启动锁、账号连接锁与主动断开 |
| `src/catalog.rs` | 只读设备发现与显示 |
| `src/platform.rs` | 本机登录来源、运行目录和连接共存检查 |
| `scripts/credentials.swift` | 预编译登录辅助程序，内存中读取已有登录 |
| `scripts/build.py` | 固定上游、应用补丁、release 构建和短命令安装 |
| `macos-headless.patch` | Rust 协议客户端、设备查询、会话与终端兼容补丁 |

协议实现来自固定版本的 [VallierDev/uu-remote-linux](https://github.com/VallierDev/uu-remote-linux)，来源记录于 `UPSTREAM.txt`。凭据不通过本地终端 IPC 传递，不写第二份令牌文件。Python 只负责构建与旧入口兼容。

更新源码后执行 `python3 scripts/build.py --install`。构建器能升级已知旧补丁，保留不冲突的本地修改；未知或冲突修改时停止。开发构建可使用 `--debug`。

`--target x86_64-unknown-linux-gnu` 可交叉构建到 `.build/dist/x86_64-unknown-linux-gnu/bin`，不覆盖本机安装。需先安装相应 Rust 目标和交叉 C 编译器。仓库提供 Zig 适配脚本；例如在装有 Zig 的 macOS 上：

```sh
rustup target add x86_64-unknown-linux-gnu
CC_x86_64_unknown_linux_gnu="$PWD/scripts/zig-cc.py" \
AR_x86_64_unknown_linux_gnu="$PWD/scripts/zig-ar.sh" \
CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER="$PWD/scripts/zig-cc.py" \
python3 scripts/build.py --target x86_64-unknown-linux-gnu
```

适配脚本默认生成 x86_64 Linux / glibc 2.28 目标，可通过 `UU_ZIG_TARGET` 调整 Zig 目标。`--target` 不能与 `--install` 同用。

2026-11-14 的迁移前版本验证过 Windows 多终端隔离和经 Windows SSH 的真实链路。2026-12-05 新设备查询已实际读取到账号设备；直接命名目标、会话管理与主动断开使用本地模拟和真实本地 socket / PTY 验证。这些是旧版本的历史证据，当前公共入口已移除 SSH 跳板；历史 SSH 验证不代表 Linux 直接 UU 链路已通过。

单层目标版本的本地验证包含 23 项原生入口测试和 32 项本地集成测试，覆盖不同 UU ID 的独立目标选择、拒绝跳板、旧配置迁移、进程与 socket 管理。协议后端沿用此前通过的 251 项回归；原生入口通过 Clippy 检查，另有一个子进程夹具按设计不单独执行。Linux 结果见 [Controller checks](https://github.com/YanLien/uu-headless-ssh/actions/workflows/controllers.yml)。本地模拟 Linux 目标不证明真实 Linux 被控服务已上线。

2026-12-05 已在真实 Windows 被控端、全程无屏幕操作下验证：PowerShell 执行、正常退出清理、活动客户端拒绝清理、后台 SIGKILL 后记录保留与恢复删除、`attach` 接回后保留任务，以及下一次新建终端前自动补清。公开 `uu connect windows` 入口通过真实本地 PTY 执行命令并用 Ctrl+] 退出；测试后远端会话、本地记录和后台连接均归零。

```sh
cargo test --locked --target-dir .build/native
cargo clippy --locked --target-dir .build/native --all-targets -- -D warnings
python3 -m unittest discover -s tests -v
```

完整协议回归（macOS 使用短临时目录，避免上游桌面模块 socket 路径过长）：

```sh
cd .build/upstream
TMPDIR=/private/tmp cargo test --locked --features headless-tools --bin uuremote-viewer -- --test-threads=1
```

`config.json`、构建目录和二进制均不提交。第三方协议兼容实现，与网易无关联；未来 UU 更新可能需要适配。非交互执行通过 `uu exec` 提供；当前没有发布通用 TCP 隧道或 VPN。

GPL-3.0，见 [LICENSE](LICENSE)。
