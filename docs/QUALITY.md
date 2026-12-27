# 提交前检查

在仓库根目录用 Git 和 Python 3.10 以上版本运行 `python3 -B .github/ci/quality.py --staged`。Windows 也可用 `python`。检查仅读取索引，部分暂存时只检查将要提交的内容，不改写文件。

要自动检查，可在确认当前仓库没有其他钩子需要保留后，执行 `git config --local core.hooksPath .githooks`。如果原来未设置此项，可用 `git config --local --unset core.hooksPath` 撤销。已有钩子可以直接调用上面的 Python 命令。

[Source quality](../.github/workflows/quality.yml) 在每个 PR 上比较合并结果与目标提交，手动运行时比较上一提交。本地复现完整检查可执行 `python3 -B .github/ci/quality.py --base origin/main --tools`，需要本地已有相应的 Git 引用和下列工具。

- 所有变更检查 Git 空白规则及冲突标记。Rust、TypeScript、C/C++、Java、Swift、Python 和 Bash 的新增行使用空格缩进，保留文件末尾换行，并检查调试语句、临时占位、异常处理或 shell 跟踪等问题。Python 还会检查语法。
- `--tools` 对变更的 Rust 文件运行 rustfmt 解析，新文件还须满足 2024 版格式。C/C++ 和 Java 用 clang-format 检查新增区域能否解析，Swift 用 swiftc 解析。Bash 用 `bash -n` 和 ShellCheck，后者报告变更行的警告和错误。工作台的严格 TypeScript 类型检查仍由桌面构建执行。
- GitHub 令牌检查覆盖全部受版本控制的文件，包括文档、工作流和二进制文件，报告仅含脱敏文件名。[契约检查](../.github/ci/verify_contracts.py) 在工作区的已跟踪文件上执行同一规则。规则只识别特定令牌前缀，提交前仍需另行检查配对材料、签名文件和本机配置。

用 `python3 -B .github/ci/test_quality.py` 运行隔离回归测试。
