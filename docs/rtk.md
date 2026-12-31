# Jcode 的 RTK 输出预览

Jcode 在本地命令成功结束后，将符合条件的完整输出交给 `rtk pipe --filter` 生成短预览。原命令照常执行，退出码保持不变。

## 启用与禁用

启动 Jcode 前，将支持 `pipe --filter` 的 `rtk`（Windows 上为 `rtk.exe`）所在目录以绝对路径加入 `PATH`，或用 `JCODE_RTK` 指定可执行文件的绝对路径。

在 PowerShell 中设置 `$env:JCODE_RTK = 'off'` 可禁用。设置该变量后，Jcode 只接受绝对路径，不再搜索 `PATH`。执行 `Remove-Item Env:JCODE_RTK` 可恢复自动查找。更改后重启 Jcode 服务进程。

## 适用范围

- 支持本地 `bash` 和 `terminal run` 返回时已成功完成的命令，包括 `cargo test`、`pytest`、`python -m pytest`、`python3 -m pytest`、`rg`、`grep`、`git diff`、`git status` 和 `git log`。
- 跳过 Code Mode、共享设备、运行中的任务、多行命令、管道、重定向及带 `--json`、`--porcelain`、`--format`、`--message-format` 或 `--pretty` 的命令。
- 仅处理 4 KiB 至 2 MiB 的完整文本。采集不全、检测到常见错误或警告前缀、RTK 不可用或超时（Windows 为 5 秒，其他平台为 2 秒）、结果校验失败时，保留常规预览。含提示的短预览须比常规预览至少节省 20% 的字节，并符合工具输出上限。

## 回查原文

看到 `[RTK … preview, … Full output: …]` 时，将 `Full output` 后的文件路径传给 `read` 的 `file_path`，用 `start_line` 和 `limit` 分段读取。短预览可能省略细节，核对匹配行或完整差异时请查看原文。
