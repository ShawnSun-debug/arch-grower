@echo off
echo %* >> "%ARCH_GIT_LOG%"
"C:\Program Files\Git\cmd\git.exe" %*
