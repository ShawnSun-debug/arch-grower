"""Paths, limits, project presets, the engine error type, Shadow Git and graph.json I/O."""

import json
import os
import time
from datetime import datetime
from pathlib import Path
from typing import TYPE_CHECKING, Any, Dict, List, Optional

if TYPE_CHECKING:  # 仅为类型注解：运行时不导入，省掉读命令的启动成本
    import subprocess

ENGINE_VERSION = "0.2.0"

def _store_home() -> Path:
    """外部状态仓库的根：默认 ~/.arch-grower。

    不能默认 `D:\\arch-grower`——Windows 路径不区分大小写，那恰好是本仓库目录
    （`D:\\Arch-Grower`），状态会被写进源码树里。要放别的盘请设 ARCH_STORE_HOME。
    """
    explicit = os.environ.get("ARCH_STORE_HOME", "").strip()
    if explicit:
        return Path(explicit).expanduser()
    return Path.home() / ".arch-grower"


def _state_index_file() -> Path:
    return _store_home() / "index.json"


def _index_key(project_root: Optional[Path] = None) -> str:
    root = (project_root or Path.cwd()).resolve()
    return str(root).replace("\\", "/").lower()


def _lookup_state_dir(project_root: Optional[Path] = None) -> Optional[Path]:
    """从全局索引里找这个工作区记录的外部状态目录。"""
    index_file = _state_index_file()
    if not index_file.exists():
        return None
    try:
        data = json.loads(index_file.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None
    entry = (data.get("projects") or {}).get(_index_key(project_root))
    if not entry:
        return None
    candidate = Path(entry)
    return candidate if candidate.exists() else None


def register_state_dir(state_dir: Path, project_root: Optional[Path] = None) -> Path:
    """把「工作区 → 状态目录」写进全局索引；项目目录里不留任何文件。"""
    index_file = _state_index_file()
    index_file.parent.mkdir(parents=True, exist_ok=True)
    try:
        data = json.loads(index_file.read_text(encoding="utf-8")) if index_file.exists() else {}
    except (OSError, ValueError):
        data = {}
    projects = data.setdefault("projects", {})
    projects[_index_key(project_root)] = str(Path(state_dir).resolve())
    index_file.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    return index_file


def _resolve_arch_dir() -> Path:
    """状态目录：显式环境变量 → 工作区 .arch → 全局索引 → 默认工作区 .arch。"""
    explicit = os.environ.get("ARCH_STATE_DIR", "").strip()
    if explicit:
        return Path(explicit).expanduser().resolve()
    local = Path(".arch")
    if local.exists():
        return local
    external = _lookup_state_dir()
    if external is not None:
        return external
    return local


ARCH_DIR = _resolve_arch_dir()
GRAPH_FILE = ARCH_DIR / "graph.json"
CONFIG_FILE = ARCH_DIR / "config.json"
SEED_FILE = ARCH_DIR / "SEED.md"
GROUND_TRUTH_FILE = ARCH_DIR / "ground_truth.md"
GRAVEYARD_FILE = ARCH_DIR / "graveyard.md"
OPEN_ITEMS_FILE = ARCH_DIR / "open_items.md"
RECORDS_FILE = ARCH_DIR / "records.json"
GROUNDING_FILE = ARCH_DIR / "grounding.json"
# Use a non-`.git` directory name inside `.arch/` so Git 2.34+ does not treat
# `.arch/` itself as a nested git repository when GIT_WORK_TREE is the project root.
SHADOW_GIT_DIR = ARCH_DIR / "shadow.git"
LEGACY_SHADOW_GIT_DIR = ARCH_DIR / ".git"
DASHBOARD_TEMPLATE = Path(__file__).resolve().parent / "dashboard_template.html"

# Only state files belong in Shadow Git snapshots; vendored `.arch/scripts/`
# and generated `.arch/dashboard.html` stay outside so `fork` never rolls back
# the engine code itself.
SHADOW_STATE_FILES = (
    SEED_FILE,
    GRAPH_FILE,
    CONFIG_FILE,
    RECORDS_FILE,
    GROUND_TRUTH_FILE,
    GRAVEYARD_FILE,
    OPEN_ITEMS_FILE,
    GROUNDING_FILE,
)

MAX_ACTIVE_HOLES = 4  # `init` seeds a 3-node walking skeleton, so the cap must leave it one slot of headroom

# File-format version of .arch/graph.json and .arch/records.json — NOT the
# engine version (that one lives in ENGINE_VERSION / .arch/scripts/VERSION).
# Bump it only when an older engine could misread a newer file.
SCHEMA_VERSION = 1


def _check_schema(data: Dict[str, Any], name: str) -> None:
    """Refuse a state file written by a newer engine.

    A missing `version` means the earliest format, which every engine reads. A
    *newer* version is the dangerous case: an old engine would silently drop the
    fields it does not know and then write the file back, destroying them.
    """
    version = data.get("version")
    if version is None:
        return
    if not isinstance(version, int) or version > SCHEMA_VERSION:
        raise ArchEngineError(
            f"{name} 的结构版本 {version!r} 高于本引擎支持的 {SCHEMA_VERSION}。\n"
            "JIT 指令：这个项目由更新版本的 arch-grower 创建。请更新引擎后重试"
            "（arch bootstrap，或用新版本重新拷贝 scripts/）。"
            "不要手工改 version 字段——那会让旧引擎静默丢掉它不认识的数据。"
        )


MAX_UNFOLDED_SOLID = 7
DEFAULT_GLOBAL_FACT_LIMIT = 3000  # characters of active `global` facts before warning
REF_WHOLE_FILE_LIMIT = 4000  # a ref without '#section' is inlined only when this small
REF_SECTION_LIMIT = 20000  # longest inlined ref section in an export-task
DEFAULT_FOCUS_CHAR_LIMIT = 8000  # focus output is trimmed past this (`arch focus --full` skips)
DEFAULT_EXPORT_TASK_CHAR_LIMIT = 30000  # total inlined ref content across one task card
FOCUS_NEIGHBOR_LIMIT = 12  # 1-Hop neighbours listed before the rest are counted
FOCUS_FOG_LIMIT = 8  # fog backlog entries listed in a focus slice

TOPOLOGIES = ("pipeline", "star", "ring")
EDGE_KINDS = ("primary", "feedback", "bidirectional")
NODE_ROLES = ("", "entry", "exit", "hub", "spoke")

PRESETS: Dict[str, Dict[str, Any]] = {
    "standard": {
        "preset": "standard",
        "default_topology": "pipeline",
        "max_depth": 2,
        "max_chain_len": 6,
        "max_hub_degree": 6,
        "max_cycle_len": 5,
        "max_active_holes": MAX_ACTIVE_HOLES,
        "max_unfolded_solid": MAX_UNFOLDED_SOLID,
        "auto_bridge_limit": 4,
        "allow_feedback": True,
        "global_fact_char_limit": DEFAULT_GLOBAL_FACT_LIMIT,
    },
    "lean": {
        "preset": "lean",
        "default_topology": "pipeline",
        "max_depth": 1,
        "max_chain_len": 5,
        "max_hub_degree": 4,
        "max_cycle_len": 4,
        "max_active_holes": 4,
        "max_unfolded_solid": 5,
        "auto_bridge_limit": 2,
        "allow_feedback": False,
        "global_fact_char_limit": 2000,
    },
    "agent": {
        "preset": "agent",
        "default_topology": "ring",
        "max_depth": 2,
        "max_chain_len": 6,
        "max_hub_degree": 6,
        "max_cycle_len": 6,
        "max_active_holes": 4,
        "max_unfolded_solid": 7,
        "auto_bridge_limit": 4,
        "allow_feedback": True,
        "global_fact_char_limit": DEFAULT_GLOBAL_FACT_LIMIT,
    },
    "platform": {
        "preset": "platform",
        "default_topology": "star",
        "max_depth": 3,
        "max_chain_len": 8,
        "max_hub_degree": 8,
        "max_cycle_len": 6,
        "max_active_holes": 5,
        "max_unfolded_solid": 9,
        "auto_bridge_limit": 4,
        "allow_feedback": True,
        "global_fact_char_limit": 4000,
    },
}


class ArchEngineError(Exception):
    """Domain error carrying JIT instructions for the Agent."""

    pass


# Modes
# -----
# `basic` keeps a project on the minimal path: one pipeline, holes, fog,
# grounding and implementation. `advanced` adds star/ring topologies,
# subsystems (fold / promote / unfold), the agent/platform presets and the
# record-maintenance tools (historical graveyard entries, rescoping facts,
# migrating old-format records).
# Ops never check the mode themselves; the CLI and MCP entry points call
# `_require_command` before dispatching.
MODES = ("basic", "advanced")
BASIC_PRESETS = ("standard", "lean")
ADVANCED_COMMANDS = (
    "fold",
    "promote",
    "unfold",
    "patch",
    "graveyard",
    "rescope",
    "legacy",
    "migrate-records",
)


def _state_needs_advanced() -> bool:
    """True when the graph or records already rely on advanced-only features."""
    if GRAPH_FILE.exists():
        try:
            graph = json.loads(GRAPH_FILE.read_text(encoding="utf-8"))
        except ValueError:
            graph = {}
        if graph.get("topology", "pipeline") != "pipeline":
            return True

        def nested(nodes: List[Dict[str, Any]]) -> bool:
            return any(n.get("status") == "super_node" or n.get("children") for n in nodes)

        if nested(graph.get("nodes") or []):
            return True
        if not RECORDS_FILE.exists():
            return True  # old md records still need `migrate-records`
    if RECORDS_FILE.exists():
        try:
            rec = json.loads(RECORDS_FILE.read_text(encoding="utf-8"))
        except ValueError:
            rec = {}
        if any(lg.get("status") != "resolved" for lg in rec.get("legacy") or []):
            return True
    return False


def _read_config_raw() -> Optional[Dict[str, Any]]:
    """Parsed config.json, or None when it is missing or unusable.

    Never raises, and never returns a non-dict: this feeds `_project_mode`,
    which answers `tools/list`. A crash there ends the whole MCP server instead
    of failing one call. Callers that need the strict behaviour use `_load_config`.
    """
    if not CONFIG_FILE.exists():
        return None
    try:
        raw = json.loads(CONFIG_FILE.read_text(encoding="utf-8-sig"))
    except (ValueError, OSError):
        return None
    return raw if isinstance(raw, dict) else None


def _corrupt_config_error() -> ArchEngineError:
    """Actionable error for an unusable config.json."""
    detail = "无法解析为 JSON"
    try:
        parsed = json.loads(CONFIG_FILE.read_text(encoding="utf-8"))
    except (ValueError, OSError):
        pass
    else:
        detail = f"顶层必须是 JSON 对象，实际是 {type(parsed).__name__}"
    return ArchEngineError(
        f".arch/config.json 已损坏：{detail}。\n"
        "JIT 指令：该文件只保存 preset 与各项上限，删除 .arch/config.json 即可回落到默认配置"
        "（standard preset），随后用 arch config --preset <名字> 重新设定。"
        "不要手工修补损坏的 JSON。"
    )


def _uses_advanced_features() -> bool:
    """True when the on-disk project (state or config) relies on advanced-only features."""
    if _state_needs_advanced():
        return True
    raw = _read_config_raw()
    if raw is not None:
        return _mode_for(raw.get("preset", "standard"), raw.get("default_topology", "pipeline")) == "advanced"
    return False


def _mode_for(preset: str, topology: str) -> str:
    """Mode a project needs for this preset and topology."""
    return "basic" if preset in BASIC_PRESETS and topology == "pipeline" else "advanced"


def _project_mode() -> str:
    """`mode` from config.json; projects from before modes are detected from their state."""
    raw = _read_config_raw()
    if raw is not None and raw.get("mode") in MODES:
        return raw["mode"]
    return "advanced" if _uses_advanced_features() else "basic"


def _advanced_hint(what: str) -> str:
    return (
        f"[ADVANCED_MODE_REQUIRED] {what} 属于 advanced 模式，当前项目处于 basic 模式（只走流水线最小路径）。"
        "JIT 指令：先确认最小路径确实不够用，并征得用户同意后运行 arch config --mode advanced"
        "（MCP：arch_config mode=advanced），再重试。"
    )


def _require_command(command: str) -> None:
    """Refuse an advanced-only CLI command (or its MCP tool) while the project is basic."""
    if command in ADVANCED_COMMANDS and _project_mode() == "basic":
        raise ArchEngineError(_advanced_hint(f"`{command}`"))


def _default_config(preset: str = "standard") -> Dict[str, Any]:
    if preset not in PRESETS:
        raise ArchEngineError(f"未知 preset '{preset}'。可选预设：{', '.join(PRESETS)}。")
    return dict(PRESETS[preset])


def _load_config() -> Dict[str, Any]:
    """Load `.arch/config.json`, filling any missing keys from its preset defaults."""
    if not CONFIG_FILE.exists():
        base = _default_config("standard")
        # Projects created before config.json kept their global fact budget in
        # records.json; carry it over so the first `config` write keeps it.
        if RECORDS_FILE.exists():
            try:
                settings = json.loads(RECORDS_FILE.read_text(encoding="utf-8")).get("settings") or {}
                legacy_limit = int(settings.get("global_fact_char_limit") or 0)
            except (ValueError, TypeError, AttributeError):
                legacy_limit = 0
            if legacy_limit > 0:
                base["global_fact_char_limit"] = legacy_limit
        base["mode"] = "advanced" if _uses_advanced_features() else "basic"
        return base
    raw = _read_config_raw()
    if raw is None:
        raise _corrupt_config_error()
    preset_name = raw.get("preset", "standard")
    base = _default_config(preset_name if preset_name in PRESETS else "standard")
    base.update(raw)
    if base.get("mode") not in MODES:
        base["mode"] = "advanced" if _uses_advanced_features() else "basic"
    return base


def _save_config(cfg: Dict[str, Any]) -> None:
    _atomic_write(CONFIG_FILE, json.dumps(cfg, indent=2, ensure_ascii=False) + "\n")


def _migrate_legacy_shadow_git() -> None:
    """Move legacy `.arch/.git` to `.arch/shadow.git` so Git 2.34+ can stage `.arch/*` files."""
    if LEGACY_SHADOW_GIT_DIR.exists() and not SHADOW_GIT_DIR.exists():
        LEGACY_SHADOW_GIT_DIR.rename(SHADOW_GIT_DIR)


def _shadow_git_exists() -> bool:
    _migrate_legacy_shadow_git()
    return SHADOW_GIT_DIR.exists()


#: `spec` 是看板右侧那句描述，只该是「一句话职责」。上限刻意收紧：agent 习惯
#: 把整段设计与验收细节都塞进来，面板就不再是可读的架构图，而是文档。
SPEC_MAX_CHARS = 80


def check_spec(spec: str) -> str:
    """校验 spec 长度并返回去空白后的文本。"""
    text = (spec or "").strip()
    if len(text) > SPEC_MAX_CHARS:
        raise ArchEngineError(
            f"spec 最多 {SPEC_MAX_CHARS} 字（当前 {len(text)} 字）。看板右侧只放一句话职责："
            "实现细节写进代码与 --summary，验收标准写进 verify / ground，不要整段塞进 spec。"
        )
    return text


def _shadow_enabled() -> bool:
    """Whether Shadow Git snapshots are written.

    `ARCH_SHADOW=off` turns every snapshot into a no-op. Each snapshot spawns
    about six sequential `git` processes (~0.5s on Windows), which dominates
    test runtime; `tests/fuzz_ops.py` already monkeypatched this away.
    Snapshots are required by `fork`, so those paths fail loudly instead of
    silently skipping the restore.
    """
    return os.environ.get("ARCH_SHADOW", "on").strip().lower() not in (
        "off",
        "0",
        "false",
        "no",
    )


def _arch_dir_is_external() -> bool:
    """状态目录在工作区之外时为真（外部存储模式）。"""
    return ARCH_DIR.is_absolute()


def _shadow_work_tree() -> Path:
    """Shadow Git 的工作树：外部存储时就是状态目录本身。"""
    return ARCH_DIR.resolve() if _arch_dir_is_external() else Path(".").resolve()


def _shadow_rel(path: str) -> str:
    """把路径换成相对工作树的形式，git 才能识别。"""
    candidate = Path(path)
    if not candidate.is_absolute():
        return candidate.as_posix()
    try:
        return candidate.resolve().relative_to(_shadow_work_tree()).as_posix()
    except ValueError:
        return str(path)


def _shadow_exists(path: str) -> bool:
    """按工作树解析存在性：外部存储时状态文件不在 cwd 里。"""
    candidate = Path(path)
    if candidate.is_absolute():
        return candidate.exists()
    return (_shadow_work_tree() / candidate).exists()


def _run_shadow_git(args: List[str], check: bool = True) -> "subprocess.CompletedProcess":
    import subprocess

    _migrate_legacy_shadow_git()
    # A parent Git process — a hook, a GUI, `git -C`, an IDE — exports GIT_DIR /
    # GIT_INDEX_FILE / GIT_WORK_TREE. Inheriting them would point the shadow
    # repository at the host repository's index and corrupt both.
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env["GIT_DIR"] = str(SHADOW_GIT_DIR.resolve())
    env["GIT_WORK_TREE"] = str(_shadow_work_tree())
    return subprocess.run(
        ["git"] + args,
        env=env,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=check,
    )


def _ensure_shadow_gitignore() -> None:
    """Keep `.arch/shadow.git/` out of the host project's main Git repo."""
    gi = ARCH_DIR / ".gitignore"
    existing = gi.read_text(encoding="utf-8") if gi.exists() else ""
    lines = [ln.strip() for ln in existing.splitlines()]
    if "shadow.git/" not in lines:
        sep = "" if (not existing or existing.endswith("\n")) else "\n"
        gi.write_text(existing + sep + "shadow.git/\n", encoding="utf-8")


def _init_shadow_git() -> None:
    if not _shadow_enabled():
        ARCH_DIR.mkdir(parents=True, exist_ok=True)
        return
    _migrate_legacy_shadow_git()
    ARCH_DIR.mkdir(parents=True, exist_ok=True)
    _ensure_shadow_gitignore()
    if not SHADOW_GIT_DIR.exists():
        SHADOW_GIT_DIR.mkdir(parents=True, exist_ok=True)
        # 一次 git init 就够：GIT_WORK_TREE 已设，git 自己会写 core.bare=false；
        # 提交身份改由 `-c` 逐次传入（见 _shadow_commit）。原先的 3 条
        # `git config` 每次几十到上百毫秒，是 init 里影子部分的主要开销。
        _run_shadow_git(["init", "--quiet"])


def _shadow_state_targets() -> List[str]:
    return [_shadow_rel(str(p)) for p in SHADOW_STATE_FILES if p.exists()]


def _tracked_arch_extras(rev: str = "") -> List[str]:
    """`.arch/` paths tracked by Shadow Git that are not state files.

    Snapshots made before the state-file whitelist staged the whole `.arch/`
    directory (e.g. `dashboard.html`). With `rev` the paths come from that
    commit, otherwise from the index.
    """
    arch = ARCH_DIR.as_posix()
    if rev:
        res = _run_shadow_git(["ls-tree", "-r", "--name-only", rev, "--", arch], check=False)
    else:
        res = _run_shadow_git(["ls-files", "--", arch], check=False)
    if res.returncode != 0:
        return []
    keep = {p.as_posix() for p in SHADOW_STATE_FILES}
    return [ln for ln in res.stdout.splitlines() if ln.strip() and ln not in keep]


def _shadow_index_bytes() -> bytes:
    """读 Shadow Git 索引原始字节；读不到返回空串。

    索引里直接带着路径名，靠它就能判断「哪些文件已跟踪、有没有历史遗留的
    `.arch/` 条目」，不必为此各起一次 `git ls-files`。
    """
    try:
        return (SHADOW_GIT_DIR / "index").read_bytes()
    except OSError:
        return b""


def _index_arch_extras(index: bytes) -> List[str]:
    """从索引字节里挑出不属于白名单的 `.arch/` 路径（老版本曾整目录暂存）。"""
    if not index:
        return []
    keep = {p.as_posix() for p in SHADOW_STATE_FILES}
    found: List[str] = []
    start = 0
    while True:
        head = index.find(b".arch/", start)
        if head < 0:
            break
        end = index.find(b"\x00", head)
        if end < 0:
            break
        path = index[head:end].decode("utf-8", "replace")
        if path not in keep and path not in found:
            found.append(path)
        start = end + 1
    return found


def _index_tracks(index: bytes, paths: List[str]) -> bool:
    """这些路径是否都已在索引里（都跟踪时可以用 `commit -a` 合并 add+commit）。

    Git 索引里一律是正斜杠，Windows 上调用方传的是反斜杠，两种都试。
    """
    if not index or not paths:
        return False
    for path in paths:
        raw = path.encode("utf-8")
        if raw not in index and path.replace("\\", "/").encode("utf-8") not in index:
            return False
    return True


def _shadow_head_sha() -> Optional[str]:
    """直接读 HEAD/分支 ref 文件拿提交号，省掉 `rev-parse` 子进程。"""
    try:
        head = (SHADOW_GIT_DIR / "HEAD").read_text(encoding="utf-8").strip()
    except OSError:
        return None
    if head.startswith("ref:"):
        ref = head.split(":", 1)[1].strip()
        try:
            return (SHADOW_GIT_DIR / ref).read_text(encoding="utf-8").strip() or None
        except OSError:
            return None
    return head or None


def _write_shadow_tag(name: str, sha: str) -> None:
    """手写 loose tag ref，等价于 `git tag -f <name>`（git 会正常识别）。"""
    ref = SHADOW_GIT_DIR / "refs" / "tags" / name
    ref.parent.mkdir(parents=True, exist_ok=True)
    ref.write_text(sha + "\n", encoding="utf-8")


def _shadow_commit(tag_name: str, message: str, paths: Optional[List[str]] = None) -> None:
    if not _shadow_enabled():
        return
    _init_shadow_git()
    index = _shadow_index_bytes()
    # 老版本把整个 `.arch/` 都暂存过，留着会让导出文件成为「已跟踪且已修改」，
    # 进而卡住 fork；这里按索引内容精准清理，且只在确实存在时起进程。
    legacy = _index_arch_extras(index)
    if legacy:
        _run_shadow_git(["rm", "--cached", "-q", "--ignore-unmatch", "--", *legacy], check=False)
    if not paths:
        targets = _shadow_state_targets()
    else:
        targets = []
        for p in paths:
            if Path(p) == ARCH_DIR:
                targets.extend(_shadow_state_targets())
            elif _shadow_exists(p):
                targets.append(_shadow_rel(str(p)))
    staged = [p for p in dict.fromkeys(targets) if _shadow_exists(p)]
    tracked = _index_tracks(index, staged)
    if staged and not tracked:
        add_res = _run_shadow_git(["add", "-f", "--", *staged], check=False)
        if add_res.returncode != 0:
            raise ArchEngineError(
                f"Shadow Git 暂存 {', '.join(staged)} 失败：{add_res.stderr.strip() or add_res.stdout.strip()}"
            )
    # 全部已跟踪时 `commit -a` 一次完成暂存+提交，省掉独立的 add 进程；
    # 首次快照或新版本新增状态文件才回退到 add + commit。
    commit_args = ["-c", "user.name=arch-grower", "-c", "user.email=arch@local", "commit"]
    if staged and tracked:
        commit_args.append("-a")
    commit_args += ["-m", message]
    # 空提交由 commit 自己报（返回 1 + "nothing to commit"）；身份用 -c 传入。
    com_res = _run_shadow_git(commit_args, check=False)
    committed = com_res.returncode == 0
    if not committed:
        detail = com_res.stderr.strip() or com_res.stdout.strip()
        if "nothing to commit" not in detail and "nothing added to commit" not in detail:
            raise ArchEngineError(f"Shadow Git 提交快照失败：{detail}")
    # 标签直接写 ref 文件：git 认 loose ref，省掉一次 `tag -f` 进程。
    head = _shadow_head_sha()
    if head:
        _write_shadow_tag(tag_name, head)
    elif committed:
        tag_res = _run_shadow_git(["tag", "-f", tag_name], check=False)
        if tag_res.returncode != 0:
            raise ArchEngineError(
                f"Shadow Git 创建标签 '{tag_name}' 失败：{tag_res.stderr.strip() or tag_res.stdout.strip()}"
            )
    # 仓库还没有任何提交：没东西可打标签，跳过（与旧行为一致）。


def _load_graph() -> Dict[str, Any]:
    if not GRAPH_FILE.exists():
        raise ArchEngineError("未找到 .arch/graph.json。请先调用 arch_init 初始化项目骨架。")
    data = json.loads(GRAPH_FILE.read_text(encoding="utf-8-sig"))
    _check_schema(data, ".arch/graph.json")
    data.setdefault("rev", 0)
    return data


def _atomic_write(path: Path, text: str) -> None:
    """Write `text` through a temp file plus os.replace.

    A crash or Ctrl-C mid-write used to leave a truncated `graph.json` /
    `records.json`, after which every later command died on JSONDecodeError.
    """
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    import tempfile

    fd, tmp = tempfile.mkstemp(dir=str(path.parent), prefix=f".{path.name}.", suffix=".tmp")
    try:
        with os.fdopen(fd, "w", encoding="utf-8", newline="") as fh:
            fh.write(text)
        # Windows 上目标文件可能被另一个进程短暂占用，os.replace 会抛 WinError 5；
        # 这属于瞬态竞争，重试几次通常就好，真正的覆盖风险由 _write_graph 的 rev 校验挡。
        for attempt in range(6):
            try:
                os.replace(tmp, path)
                break
            except PermissionError:
                if attempt == 5:
                    raise
                time.sleep(0.02)
    except BaseException:
        try:
            os.unlink(tmp)
        except OSError:
            pass
        raise


def _graph_write_lock(timeout: float = 5.0) -> Dict[str, Any]:
    """跨进程互斥锁（O_EXCL 锁文件）。覆盖「读 rev → 校验 → rename」这段临界区。

    纯 CAS 是 TOCTOU：两个进程可以同时读完 rev、同时认为自己是基于最新版本。
    锁把检查与写入串起来，第二个进程进锁后必然看到新的 rev。
    """
    lock_path = GRAPH_FILE.parent / (GRAPH_FILE.name + ".lock")
    deadline = time.time() + timeout
    while True:
        try:
            fd = os.open(str(lock_path), os.O_CREAT | os.O_EXCL | os.O_WRONLY)
            return {"fd": fd, "path": lock_path}
        except FileExistsError:
            try:
                if time.time() - lock_path.stat().st_mtime > 10:  # 崩溃残留的陈旧锁
                    lock_path.unlink()
                    continue
            except OSError:
                pass
            if time.time() > deadline:
                raise ArchEngineError("另一个进程正在写图（等待 5 秒仍未获锁），请稍后重试")
            time.sleep(0.01)


def _release_graph_lock(lock: Dict[str, Any]) -> None:
    try:
        os.close(lock["fd"])
    except OSError:
        pass
    try:
        os.unlink(lock["path"])
    except OSError:
        pass


def _write_graph(data: Dict[str, Any]) -> None:
    """Write graph.json as is. Callers must have validated it (see kernel.GraphTx).

    写入前做一次乐观锁校验：data 里带 `_expected_rev` 时它必须与磁盘上的 rev 一致，
    否则说明另一个进程先改过图，本次写入会静默丢掉对方的修改——直接拒绝。
    「读 rev → 校验 → rename」整体在跨进程锁内完成，避免检查通过后又被插队。
    """
    payload = dict(data)
    expected = payload.pop("_expected_rev", None)
    forced = os.environ.get("ARCH_FORCE_WRITE", "").strip().lower() in ("1", "true", "on", "yes")
    lock = _graph_write_lock()
    try:
        on_disk = 0
        if GRAPH_FILE.exists():
            try:
                on_disk = int(json.loads(GRAPH_FILE.read_text(encoding="utf-8-sig")).get("rev", 0))
            except (ValueError, OSError):
                on_disk = 0
        if expected is not None and int(expected) != on_disk and not forced:
            raise ArchEngineError(
                f"图已被其他进程修改（rev {expected} → {on_disk}），本次写入已放弃。\n"
                "JIT 指令：直接重跑本命令即可基于最新图重算；"
                "确认要强制覆盖时设 ARCH_FORCE_WRITE=1（会丢掉对方的修改）。"
            )
        if not payload.get("version"):
            payload["version"] = SCHEMA_VERSION
        payload["rev"] = on_disk + 1
        _atomic_write(GRAPH_FILE, json.dumps(payload, indent=2, ensure_ascii=False) + "\n")
    finally:
        _release_graph_lock(lock)


def _load_config_if_any() -> Optional[Dict[str, Any]]:
    """Config for optional use: None when absent, but a corrupt file still raises.

    Swallowing the error here used to mean a corrupt config made every write
    validate against default limits instead of the project's own.
    """
    if not CONFIG_FILE.exists():
        return None
    return _load_config()


def _save_graph(data: Dict[str, Any]) -> None:
    """Validate (per ARCH_INVARIANTS) and write graph.json."""
    from .invariants import enforce  # lazy: invariants imports this module

    enforce(data, _load_config_if_any())
    _write_graph(data)


def _today() -> str:
    return datetime.now().strftime("%Y-%m-%d")


def _graph_if_any() -> Optional[Dict[str, Any]]:
    return _load_graph() if GRAPH_FILE.exists() else None
