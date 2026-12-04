# 09: doctor 诊断与受控修复

**What to build:** 用户可在插件内检查图不变式、失效记录作用域和运行环境；fix 只生成计划，apply 才写盘，并返回修复命令。

**Blocked by:** 05, 06, 07, 08

**Status:** ready-for-agent

- [ ] 干净项目、坏图、坏作用域、缺 Git/影子仓库等场景输出与 Python 一致
- [ ] 每个不变式违规都给出对应修复提示
- [ ] fix 在未 apply 时不写盘；apply 执行自环/重复边/失效作用域修复
- [ ] 修复后复查通过、rev/快照行为与 Python 一致
- [ ] doctor 结果在插件工具调用中可读且不被错误包装
