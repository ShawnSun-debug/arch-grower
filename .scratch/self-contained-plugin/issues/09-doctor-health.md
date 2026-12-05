# 09: doctor 诊断与受控修复

**What to build:** 用户可在插件内检查图不变式、失效记录作用域和运行环境；fix 只生成计划，apply 才写盘，并返回修复命令。

**Blocked by:** 05, 06, 07, 08

**Status:** resolved

- [x] 干净项目、坏图、坏作用域、缺 Git/影子仓库等场景输出与 Python 一致
- [x] 每个不变式违规都给出对应修复提示
- [x] fix 在未 apply 时不写盘；apply 执行自环/重复边/失效作用域修复
- [x] 修复后复查通过、rev/快照行为与 Python 一致
- [x] doctor 结果在插件工具调用中可读且不被错误包装

## Result

- 新增 `doctor`：只读输出 I1–I11 违规、对应修复命令、孤儿记录作用域、D1–D4 实现证据漂移、git/影子快照/launcher 环境检查。
- `--fix` 为 dry-run；`--fix --yes` 才修复无争议项（自环、完全重复边、记录部分失效 scope），全部修复项落盘前打快照。
- 健康项目整段输出与 Python golden 逐字节一致；warn 模式会明确提示仍会写坏图；全量 Rust 93/93。
