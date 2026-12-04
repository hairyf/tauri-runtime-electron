# API 验收示例与多平台 CI 记录

## 当前逐成员结果

提交 `4fb041d9854a3a2f7a4051f83df530c74082ef8c` 的 [CI 40483922198 / attempt 1](https://github.com/hairyf/tauri-runtime-electron/actions/runs/40483922198/attempts/1) 已完成，8 个作业全部成功。三平台各 9 个真实 Electron 套件全部返回 0，27 份原始日志的行为 marker 与结果 JSON 逐项一致。

| 范围 | 通过 / 官方适用成员 |
| --- | --- |
| Windows | 146/169（86.4%） |
| macOS | 152/181（84.0%） |
| Linux（X11） | 136/158（86.1%） |
| 全部适用平台均通过 | **154/192（80.2%）** |

剩余 38 个官方成员尚未完整验证，不计支持；5 个 Electron 扩展独立三平台通过，不补官方分母。用途、各平台结果及具体断言见 [逐成员表](coverage.md)，可重现输入见 [27 份证据快照](coverage-evidence.json)。原始日志下载：[Windows](https://github.com/hairyf/tauri-runtime-electron/actions/runs/40483922198/artifacts/12724930913)、[macOS](https://github.com/hairyf/tauri-runtime-electron/actions/runs/40483922198/artifacts/12723918135)、[Linux](https://github.com/hairyf/tauri-runtime-electron/actions/runs/40483922198/artifacts/12724013281)。

本次还通过三平台桥接回归、真实 TypeScript 检查及六个官方案例功能检查；Windows 另检查透明窗口案例。官方进程内 opener、GTK/AppKit/WebView 原生互操作、Wayland、安装态集成和截图目视结论仍有各自边界。以上证据只属于所列提交，不自动证明后续修改。

复核本轮结果：

```bash
node tests/checks/coverage.mjs --evidence <下载的证据目录> --commit 4fb041d9854a3a2f7a4051f83df530c74082ef8c --run 40483922198/1 --require-platforms --require-suites --min-percent 80
```

不带 `--evidence` 时，文档生成器读取已提交快照；实时 CI 始终显式传入本轮 SHA、attempt 和原始证据，不继承快照通过项。

## 历史案例记录

以下保留旧轮次的 CI 案例记录，不作为当前逐成员分数来源。

CI 验证提交：`26c17a9008edfcb83b0679cb50224b5eb5c7523b`。本报告记录已有证据和限制，不把 CI 绿灯解释为全部能力覆盖。

[GitHub Actions 39858533463](https://github.com/hairyf/tauri-runtime-electron/actions/runs/39858533463) 已完成，五个作业全部成功，工作区和两个源码子仓库均无未提交修改。

| 作业 | 最终结果 | 实际执行范围 |
| --- | --- | --- |
| Windows | 成功 | Rust 检查、测试、构建，真实窗口 66 项检查，六个官方案例功能断言 |
| macOS | 成功 | Rust 检查、测试、构建，真实窗口 59 项检查，六个官方案例功能断言 |
| Linux | 成功 | Rust 检查、测试、构建，xvfb + openbox 下真实窗口 52 项检查，六个官方案例功能断言 |
| Node regressions | 成功 | 原生产协议/认证 IPC、原生子视图布局与分派脚本回归 |
| coverage | 成功 | 实现与生成的能力清单一致 |

三平台重复执行的六个官方案例是 `helloworld`、`state`、`resources`、`commands`、`isolation`、`streaming`。每个平台都上传了日志、断言和原始截图；远端截图的自动结果仍明确标记视觉审阅待完成。

- [Windows 证据](https://github.com/hairyf/tauri-runtime-electron/actions/runs/39858533463/artifacts/12461960072)
- [macOS 证据](https://github.com/hairyf/tauri-runtime-electron/actions/runs/39858533463/artifacts/12461550812)
- [Linux 证据](https://github.com/hairyf/tauri-runtime-electron/actions/runs/39858533463/artifacts/12460214796)

## 历史本地案例记录

本地十三例的逐例结果（`result.json`）、目视记录（`visual-review.json`）、原图与 `visual-ledger.json` 都不在当前树中，因此不再链接，也不作为当前逐成员分数来源。下面的未完成事项沿用当时逐例验收的结论，作为未完成清单保留。

## 尚未通过的事项

1. **API 原生菜单回调。** 原 Sortable 拖放可插入 Normal/Check 行，菜单句柄中的条目和状态可读取，但实际命令没有进入 Rust Console 回调，等待超时。Tauri/muda 的 Windows 子类回调不能跨 Electron 与 Rust 两个进程直接安装，返回 HWND 本身不能解决这一点。没有伪造菜单回调来满足测试。
2. **拖动案例最后的双击/恢复验收。** `native-observations.json` 记录了 `maximized: true` 和实际窗口尺寸变化；后续原生截图因重叠窗口被拒绝。23 条拖动断言不能代替未完成的恢复流程。
3. **API 截图中 Auto 主题与状态、子窗元数据的稳定时刻。** 视觉审阅发现 Auto 截图的暗色内容与采集的系统亮色状态存在不一致；子窗 Welcome 截图尚显示默认元数据。它们只支持部分可见结论，不能按旧图片或最终 getter 补记通过。
4. **托盘与原生菜单的真实 OS 操作。** Create/Remove 按钮变化不证明通知区图标、提示、左右点击、菜单弹出与选择均正确。
5. **WebRTC 真设备。** 本机返回 `NotFoundError: Requested device not found`，未伪造设备或录制私人媒体。原示例的流清理逻辑也需要在有真实设备时独立验收。
6. **文件关联的安装态集成。** 开发命令的 argv 测试没有安装注册表/桌面关联，系统双击路径仍需安装包环境。
7. **其他原生效果与平台限制。** 菜单加速键、原生效果、部分光标能力、Linux/Wayland、GTK/native webview 互操作等仍按 README 和能力清单列出的限制处理。六例三平台 CI 不能代替这些能力的专门验证。

## 重复运行

在仓库根目录，已初始化源码子仓库并具备 Node.js 24+、pnpm、Rust 和系统依赖后：

```bash
pnpm install --frozen-lockfile
pnpm example                       # 唯一的交互式 API 面板
pnpm --dir example dev             # 仅 Vite 前端；桌面 IPC 需用 tauri dev
pnpm --dir example build           # Vite 静态构建
pnpm --dir example typecheck
pnpm --dir example tauri build --debug --no-bundle
pnpm check                         # 面板真实窗口自动验收
pnpm test:examples transparent      # tests/assets/transparent 回归夹具
pnpm test:runtime                   # Rust 逐成员运行时套件
```

旧的脚本和十三例运行入口已移除，本地十三例记录不在当前树中。当前 [example](../example/package.json) 是一个 pnpm workspace 包，参考 `source/tauri` 的标准布局，编译使用相同版本的发布 crate，不再复制整个源码树或重写官方回调。前端采用 React、Tailwind CSS 和严格 TypeScript，脚本直接使用 `vite`、`vite build` 和 `tauri`。Tauri CLI 通过 [配置](../example/src-tauri/tauri.conf.json) 启动 Vite / 构建静态资源；[Vite 配置](../example/vite.config.ts) 生成与逐成员表同源的完整 API 清单，不再使用自定义启动器。透明窗口迁到 [测试夹具](../tests/assets/transparent/tauri.conf.json)，其 checks 继续验证原生效果与拖动。

面板将**本次实测**和**存档 CI**分列：独立测试窗口用于读取状态、修改后读回、事件和关闭断言；未执行的平台专有、原生互操作及生命周期项目保持未验证，不计通过。所有 API 都列出不等于本次已测全。页面支持按名称/分组/状态筛选、重新运行、导出本次 JSON。自动检查保存日志、截图和结果到 `target/example-checks/coverage/`；失败、启动错误或阻塞返回非零。导出的本地结果不作为 exact-commit CI 逐成员证据导入。桌面测试按顺序执行，截图仍需人工审阅。
