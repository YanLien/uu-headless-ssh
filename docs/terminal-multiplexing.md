# 多 session 与多终端

模型是 **一条 UU 连接 → 多个 session → 每个 session 下多个独立终端**。session 是命名的管理分组；终端才是运行 PowerShell、bash、zsh 等 Shell 的实际环境。

## 使用

示例用 `office` 代表目标。将它换成自己的配置别名或 UU 设备 ID。

```sh
uu connect office
uu session new office dev
uu session new office build
uu terminal new office dev api
uu terminal new office dev logs
uu terminal new office build api
uu terminal new office build logs
uu sessions office
uu terminal list office dev
uu terminal attach office dev api
```

在不同 Ghostty 窗口里接入不同终端即可并行操作。每个终端有自己的进程、变量、目录和输入输出；同组内的两个 Shell 也互不混流。

| 操作 | 作用 | 保留内容 |
| --- | --- | --- |
| `connect TARGET` | 建立并保持连接，不创建 Shell | 各 session 及终端 |
| `session new TARGET NAME` | 创建空的 session | 不创建终端 |
| `sessions TARGET` / `session list TARGET` | 列出命名分组及登记终端数 | 只读查询 |
| `terminal new TARGET SESSION [NAME]` | 在指定组内创建保留终端 | 显示名称、ID 和接入命令，不自动接入 |
| `terminal list TARGET SESSION` | 只列出该组的终端 | 已结束的登记成员显示 exited |
| `terminal attach TARGET SESSION NAME_OR_ID` | 接入指定成员 | Ctrl+] 或关闭本地窗口只分离 |
| `terminal close TARGET SESSION NAME_OR_ID` | 结束该组的指定终端 | 组及其他终端保留 |
| `session close TARGET NAME` | 结束该组全部终端并删除组 | 其他 session 不受影响 |
| `disconnect TARGET` | 关闭空闲连接 | 保留 session 与终端；有活跃客户端则拒绝 |

以上管理查询支持 `--json`，交互 `terminal attach` 不使用 JSON。Shell 内的 `exit` 会结束该终端。旧 `new / attach / close / list / terminal` 平面入口继续处理未分组的原生终端，推荐新脚本使用分层入口。

名称按 session 分开：`office/dev/api` 和 `office/build/api` 是不同终端，实际命令使用空格分隔这三个选择条件。列表同时显示名称和数字 ID，数字 ID 也始终能用于接入和关闭。重复名称在创建远端 Shell 前拒绝；包含多个名称的关闭请求会先确认全部选择条件。

显式名字创建后的文本示例：

```text
终端 / Terminal: api   ID: TERMINAL_ID   Session: dev
Attach: uu terminal attach office dev api
```

省略名字时自动分配 `terminal-数字ID`，为旧脚本保留数字 stdout，接入提示放在 stderr。`--json` 返回 `session`、`name`、`terminal_id` 和 `persistent`。旧版成员记录读取时补全名字，不创建新的远端终端；下次修改元数据时再提交新版格式。

## 持久性与归属

分组在本机私有状态目录保存，按目标、账号和控制端身份隔离；其他控制端不会自动同步分组。UU App 仍能看到各个实际终端。本工具的 session 分组是高于 UU 原生 TERM 终端的管理对象，不会把已有未分组终端自动归入某组。

分组记录只包含会话名称、UUID、终端名称、稳定终端 ID 和初始创建时间。组名相同而 UUID 不同，表示组已经删除后重建；旧的异步创建请求不能写进这个新组。元数据写失败时，不把尚未保存成员关系的远端终端交付为成功保留终端。

终端创建先登记临时清理意图，用 OPEN 前后清单差异确认稳定 ID，再把带创建身份的成员写入 session。分离并确认终端仍存在后，才解除自动清理责任。控制端或后台重启后，成功保留的分组和终端继续存在；未完成创建仍由原有恢复记录处理。

关闭操作只处理选定组中已登记的成员。远端稳定 ID 和初始创建时间必须一致才会发送 KILL；记录缺失或编号被复用时，只清除旧关联，不结束替代进程。每个成员的处理进度单独保存，中断和重试不会丢掉尚未完成的记录。主动关闭的终端会通知对应的本地客户端退出。

## 传输编号

同一目标的所有组与终端使用一个信令 WebSocket 和一个 WebRTC peer。UU TERM 帧头的传输编号与清单中的稳定 ID 分开处理：

- 传输编号负责 OPEN 回复、STDIN、STDOUT、RESIZE 与 DETACH 的分流。
- 稳定远端 ID 负责接回、明确关闭和持久归属；新入口把它显示为 `terminal_id`。
- 新建请求的 JSON `session_id = 0` 是现有 UU 协议字段，不是本工具的命名 session。

Windows 实机验证，同一 peer 上用两个不同正值帧头编号、配合 `session_id = 0`，可创建两个独立 PowerShell。正式实现采用随机正值起始编号并递增，排除已知远端 ID 和活跃传输编号，当前 peer 内不重复分配新建编号。已有终端的接回使用兼容协议，并额外验证所属组和创建身份。

正值 OPEN 帧头不提供删除权限。旧被控端若返回共享传输编号 `0`，继续拒绝第二个活跃终端；返回已被占用的其他编号也会拒绝接入。UU 协议没有原子的“按创建身份比较后关闭”，因此仍不能宣称跨控制端的绝对排他保证。

## 验证范围

2026-12-06，macOS 控制端到原生 Windows 被控端的公开命令通过 20 项无屏幕实测：

- `connect` 不创建终端；显式连接超过原空闲期限仍保持。
- 新建两个空 session 不创建 Shell；随后每组新建两个 PowerShell，分组清单与成员清单一致。
- 两组都使用 api / logs 名称，四个 PowerShell 的 PID 不同、变量和输入输出独立；按名称准确接入，跨组 ID 接入被拒绝，重复名称没有创建额外 Shell。
- 名称与数字 ID 都能分离再接回同一进程；按名称关闭一个终端，组内其他终端和另一组继续工作。
- 关闭整个 session，组内活跃客户端退出，另一组的两个终端仍可执行命令。
- 强制结束本测试后台后重连，剩余分组、成员关系、终端名称、PowerShell PID 和变量恢复；没有把保留终端当作临时残留删除。
- 活跃终端使断开请求被拒绝；最终关闭实验分组并断开成功。未分组的原有终端保留，实验分组、终端及临时清理记录均无残留。

本地测试包括 271 个后端测试、26 个启动器测试、45 个安装后 CLI 测试，另一个启动器夹具保持原有忽略设置。Linux x86_64 控制端已通过交叉构建；原生设备验证范围仍限于上述 Mac → Windows 组合，不代表所有被控端版本或长期高负载均已验证。
