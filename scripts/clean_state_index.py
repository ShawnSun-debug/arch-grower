"""清理 ~/.arch-grower/index.json 的残留条目（本仓库根 + 已不存在的目标目录）。"""

import json
from pathlib import Path

index = Path.home() / ".arch-grower" / "index.json"
data = json.loads(index.read_text(encoding="utf-8"))
projects = data.get("projects", {})
kept = {}
dropped = []
for key, target in projects.items():
    if key == "d:/arch-grower" or not Path(target).exists():
        dropped.append(key)
    else:
        kept[key] = target
data["projects"] = kept
index.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
print(f"dropped={len(dropped)} kept={len(kept)}")
