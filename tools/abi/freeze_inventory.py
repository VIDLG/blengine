"""Render the human-readable ABI freeze inventory from the reviewed snapshots.

The six `api-snapshots/*.txt` files are the *machine* form of what a freeze promises: any drift
fails `just binding snapshot-check` until someone reviews it. A person signing a freeze needs the
same content in a form they can read, plus the two things the snapshots do not carry: the JS spec
surface and the failure `code` space.

This script never decides anything and never writes outside `docs/research/`. Its output is
regenerated and compared by `tools/tests/abi/test_freeze_inventory.py`, so the document cannot drift
from the reviewed snapshots it summarizes.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

PROJECT_ROOT = Path(__file__).resolve().parents[2]
SNAPSHOT_ROOT = PROJECT_ROOT / "api-snapshots"
SPEC_ROOT = PROJECT_ROOT / "integrations" / "react-native-bleng" / "src" / "types"
JS_SRC_ROOT = PROJECT_ROOT / "integrations" / "react-native-bleng" / "src"
OPERATION_SOURCE = JS_SRC_ROOT / "operation.ts"
INDEX_SOURCE = JS_SRC_ROOT / "index.ts"
FAILURE_SOURCES = (
    PROJECT_ROOT / "crates" / "bleng-core" / "src" / "contract" / "types.rs",
    PROJECT_ROOT / "crates" / "bleng" / "src" / "failure.rs",
    PROJECT_ROOT / "crates" / "bleng-ffi" / "src" / "failure.rs",
    PROJECT_ROOT / "crates" / "bleng-ffi" / "src" / "central.rs",
    PROJECT_ROOT / "crates" / "bleng-ffi" / "src" / "views" / "adapter.rs",
    PROJECT_ROOT / "crates" / "bleng-ffi" / "src" / "views" / "scan.rs",
    PROJECT_ROOT / "crates" / "bleng-ffi" / "src" / "views" / "notification.rs",
)
OUTPUT = PROJECT_ROOT / "docs" / "research" / "abi-freeze" / "abi-freeze-inventory.md"

# One component per line, three generated languages each.
COMPONENTS = (
    ("bleng-core", "bleng_core · shared DTOs"),
    ("bleng", "bleng_ffi · Central & views"),
)
LANGUAGES = ("rust", "kotlin", "swift")

_DECLARATIONS = (
    re.compile(r"^pub (?:struct|enum|trait) (\w+)"),
    re.compile(r"^(?:class|data class|sealed class|object|interface|enum class) (\w+)"),
    re.compile(r"^(?:class|enum|struct|protocol) (\w+)"),
)
_JS_INTERFACE = re.compile(r"^export interface (\w+)")
_JS_ALIAS = re.compile(r"^export type (\w+)")
_JS_METHOD = re.compile(r"^  (\w+)\(([^)]*)\): (.+)$")
_JS_READONLY_PROP = re.compile(r"^  readonly (\w+): (.+)$")
_JS_METHOD_START = re.compile(r"^  (\w+)\((.*)$")
_JS_METHOD_JOINED = re.compile(r"^(\w+)\((.*)\):\s*(.+)$")
# A direct TypeScript declaration (not a re-export) is `export [async] function/class/...` or a
# type alias/interface. Overloaded functions repeat the same name; callers dedupe.
_JS_EXPORT_DECL = re.compile(
    r"^export (?:const|interface|type|(?:async )?function|class) (\w+)"
)
# A convenience re-export in `src/index.ts`: `export { A, B } from './mod'` (values or types).
# The `'\./(\w+)'` source specifier deliberately excludes `'./types/*'` re-exports, so the
# public type surface is never mistaken for the hand-written convenience layer.
_INDEX_CONVENIENCE = re.compile(
    r"^export (?:type )?\{([^}]*)\} from '\./(\w+)'", re.MULTILINE | re.DOTALL
)
_CODE = re.compile(r'"([a-z][a-z0-9_]*(?:\.[a-z0-9_]+)*)"')
_FUNCTION = re.compile(r"^\s*(?:pub(?:\((?:crate|super)\))? )?(?:async )?fn (\w+)")

# The path prefixes the delegated mappers (`ble_failure` / `gate_failure`) prepend. They appear as
# literals in their callers, not as `bleng.<code>` suffixes, so they are reported separately.
FAILURE_PATHS = (
    "ble",
    "bleng.operation",
    "bleng.assembly",
    "bleng.cleanup",
    "provider",
)
VERBATIM_PREFIXES = (
    "central.",
    "delivery.",
    "adapter.",
    "companion.",
    "bond_progress.",
    "scan.",
    "notification.",
    "invalid_",
)
VERBATIM_EXACT = ("provider", "invalid_timeout")


def snapshot_path(component: str, language: str) -> Path:
    """The reviewed snapshot for one component in one generated language."""
    return SNAPSHOT_ROOT / f"{component}-{language}.txt"


def declarations(path: Path) -> list[str]:
    """Top-level type names one snapshot declares, in the snapshot's own order."""
    names: list[str] = []
    for line in path.read_text(encoding="utf-8").splitlines():
        for pattern in _DECLARATIONS:
            found = pattern.match(line)
            if found is not None:
                names.append(found.group(1))
                break
    return names


def spec_surface() -> list[
    tuple[str, list[tuple[str, list[tuple[str, str, str]]]], list[str]]
]:
    """Every public spec: interfaces with their methods, and the union aliases beside them."""
    specs = []
    for path in sorted(SPEC_ROOT.glob("*.ts")):
        interfaces: list[tuple[str, list[tuple[str, str, str]]]] = []
        aliases: list[str] = []
        current: str | None = None
        methods: list[tuple[str, str, str]] = []
        pending_method: list[str] | None = None
        for line in path.read_text(encoding="utf-8").splitlines():
            if pending_method is not None and current is not None:
                pending_method.append(line.strip())
                joined = " ".join(pending_method)
                matched = _JS_METHOD_JOINED.match(joined)
                if matched is not None:
                    args = (
                        re.sub(r"\s+", " ", matched.group(2))
                        .strip()
                        .rstrip(",")
                        .strip()
                    )
                    methods.append((matched.group(1), args, matched.group(3).strip()))
                    pending_method = None
                continue
            interface = _JS_INTERFACE.match(line)
            if interface is not None:
                if current is not None:
                    interfaces.append((current, methods))
                current, methods = interface.group(1), []
                pending_method = None
                continue
            alias = _JS_ALIAS.match(line)
            if alias is not None:
                aliases.append(alias.group(1))
                continue
            prop = _JS_READONLY_PROP.match(line)
            if prop is not None and current is not None:
                methods.append((f"readonly {prop.group(1)}", "", prop.group(2)))
                continue
            method = _JS_METHOD.match(line)
            if method is not None and current is not None:
                methods.append((method.group(1), method.group(2), method.group(3)))
                continue
            if current is not None and _JS_METHOD_START.match(line) is not None:
                pending_method = [line.strip()]
        if current is not None:
            interfaces.append((current, methods))
        specs.append((path.name.removesuffix(".ts"), interfaces, aliases))
    return specs


def operation_exports() -> list[str]:
    """The D7 async/await layer: names `operation.ts` actually exports, overloads deduped.

    Derived from source on purpose. A hand-typed list would stop matching a rename or removal
    in `operation.ts` without any gate noticing, which is exactly the drift a freeze forbids.
    """
    names: list[str] = []
    for line in OPERATION_SOURCE.read_text(encoding="utf-8").splitlines():
        found = _JS_EXPORT_DECL.match(line)
        if found is not None and found.group(1) not in names:
            names.append(found.group(1))
    return names


def index_convenience_exports() -> dict[str, list[str]]:
    """Non-spec re-exports in `src/index.ts` plus the `./react` subpath (`provider.ts`), grouped by module."""
    modules: dict[str, list[str]] = {}
    text = INDEX_SOURCE.read_text(encoding="utf-8")
    for found in _INDEX_CONVENIENCE.finditer(text):
        module = found.group(2)
        names = [name.strip() for name in found.group(1).split(",") if name.strip()]
        modules.setdefault(module, []).extend(names)
    provider_path = INDEX_SOURCE.parent / "provider.ts"
    if provider_path.is_file():
        provider_names: list[str] = []
        for line in provider_path.read_text(encoding="utf-8").splitlines():
            found = _JS_EXPORT_DECL.match(line)
            if found is not None and found.group(1) not in provider_names:
                provider_names.append(found.group(1))
        if provider_names:
            modules.setdefault("provider", []).extend(
                n for n in provider_names if n not in modules.get("provider", [])
            )
    return modules


def _bodies_by_function() -> dict[str, list[str]]:
    bodies: dict[str, list[str]] = {}
    for source_path in FAILURE_SOURCES:
        current: str | None = None
        for line in source_path.read_text(encoding="utf-8").splitlines():
            found = _FUNCTION.match(line)
            if found is not None:
                current = found.group(1)
                bodies.setdefault(current, [])
                continue
            if current is not None:
                bodies[current].extend(_CODE.findall(line))
    return bodies


def failure_code_groups() -> list[tuple[str, str, list[str]]]:
    """The four wire shapes a `code` can take, each with its own literals.

    Grouping by shape rather than by function keeps prefixed (`bleng.*`, `bleng.dispatch_rejected.*`,
    `<path>.*`) and verbatim (`central.*`, `delivery.*`, `adapter.*`, `companion.*`,
    `bond_progress.*`, `provider`, `invalid_timeout`) codes honest regardless of where they are
    emitted.
    """
    bodies = _bodies_by_function()
    main = [
        code
        for code in bodies.get("bleng_failure", [])
        if code not in FAILURE_PATHS
        and code not in VERBATIM_EXACT
        and not code.startswith(VERBATIM_PREFIXES)
    ]
    dispatch = list(bodies.get("dispatch_failure", []))
    delegated = [
        code
        for function in ("ble_failure", "gate_failure")
        for code in bodies.get(function, [])
    ]
    prefixed_only = frozenset({"dispatch_failure", "ble_failure", "gate_failure"})
    verbatim = [
        code
        for function, codes in bodies.items()
        if function not in prefixed_only
        for code in codes
        if code.startswith(VERBATIM_PREFIXES) or code in VERBATIM_EXACT
    ]
    return [
        ("bleng.<code>", "BlengError 映射", _unique(main)),
        (
            "bleng.dispatch_rejected.<code>",
            "CommandDispatchError 映射",
            _unique(dispatch),
        ),
        (
            "<path>.<code>",
            "ble_failure / gate_failure，path ∈ "
            + "、".join(f"`{path}`" for path in FAILURE_PATHS),
            _unique(delegated),
        ),
        (
            "原样",
            "Central / FFI / 观测通道与输入校验直接产生，不经前缀组合",
            _unique(verbatim),
        ),
    ]


def _unique(values: list[str]) -> list[str]:
    seen: list[str] = []
    for value in values:
        if value not in seen:
            seen.append(value)
    return seen


def render() -> str:
    lines: list[str] = [
        "# ABI freeze inventory（人可读版）",
        "",
        "> 本文件由 `pixi run python -m tools.abi.freeze_inventory` 生成，并由",
        "> `tools/tests/abi/test_freeze_inventory.py` 断言与 `api-snapshots/` 一致。**不要手改。**",
        "",
        "它是冻结**清单**，不是冻结公告：ABI 未冻结，Phase 退出条件不由本文改变。六份 reviewed 快照是",
        "机械替身（任何漂移让 `snapshot-check` 失败），本文是给人签名看的同一份形状 + 快照里没有的两块",
        "（JS/规格面与失败 `code` 空间）。决定本身见",
        "[`abi-freeze-review-packet.md`](abi-freeze-review-packet.md)。",
        "",
        "## 1. Rust Stable UniFFI 形状",
        "",
        "| component | rust | kotlin | swift |",
        "|---|---|---|---|",
    ]
    for name, label in COMPONENTS:
        cells = [
            f"{len(declarations(snapshot_path(name, language)))} 个声明"
            for language in LANGUAGES
        ]
        lines.append(f"| `{name}`（{label}） | {' | '.join(cells)} |")
    lines.append("")
    for name, label in COMPONENTS:
        lines += [f"### `{name}` 逐符号", ""]
        for language in LANGUAGES:
            names = declarations(snapshot_path(name, language))
            lines.append(
                f"- **{language}**（{len(names)}）："
                + "、".join(f"`{item}`" for item in names)
            )
        lines.append("")

    lines += ["## 2. JS / 规格面", ""]
    for spec, interfaces, aliases in spec_surface():
        lines += [f"### `{spec}.ts`", ""]
        for interface, methods in interfaces:
            lines.append(f"- `{interface}`")
            for method, args, result in methods:
                if method.startswith("readonly "):
                    lines.append(f"  - `{method}: {result}`")
                else:
                    lines.append(f"  - `{method}({args}): {result}`")
        if aliases:
            lines.append("- 联合/别名：" + "、".join(f"`{alias}`" for alias in aliases))
        lines.append("")
    lines += [
        "入口标识（D9）：包名 `@blengine/react-native`、`createBlengCentral()`、",
        "`getBlengCentral()`、`BlengProvider`、`BlengCentral`。",
        "JS 便利面（`src/index.ts` 的非规格再导出，冻结时一并算）：",
    ]
    convenience = index_convenience_exports()
    # The D7 line is the implementation's own export set, not the re-export list: if `index.ts`
    # ever drops a name, `test_freeze_inventory` fails instead of the document quietly shrinking.
    convenience["operation"] = operation_exports()
    for module, names in convenience.items():
        label = "（D7 的 async/await 派生层）" if module == "operation" else ""
        lines.append(
            f"- `./{module}`{label}：" + "、".join(f"`{name}`" for name in names)
        )
    lines += [
        "",
        "## 3. 失败 `code` 空间（D4：只允许追加）",
        "",
        "一个 `code` 只有在下列四种组合下才是 wire 字符串，所以按**形状**分组：同一形状内的",
        "字面量就是全部可选值。",
        "两端的错误映射不做二次命名，桥级仅额外产生 `bridge_failure`。",
        "",
    ]
    for shape, label, literals in failure_code_groups():
        lines += [
            f"### `{shape}` — {label}（{len(literals)}）",
            "",
            "```text",
            *literals,
            "```",
            "",
        ]
    lines += [
        "新增 `code` 是允许的（追加）；重命名或删除需要解冻评审。",
        "",
        "## 4. 明确不冻结",
        "",
        "- marker 字符串、evidence JSON schema、fixture contract/profile、`tools/` 与 recipe、任何 `*_ledger`。",
        "- 场景计划与宿主动作（`tools/rf/plans.py`）：运行期数据，不是 ABI。",
        "- native bundle id / package 名：留到真正对外发布时再核对（D9）。",
        "",
        "## 5. 签名",
        "",
        "| 项 | 决定 |",
        "|---|---|",
        "| D1 跨语言关闭命名 | 保持本地惯用名 |",
        "| D2 事件读取粒度 | 按能力 pull |",
        "| D3 deadline 表达 | 显式 `timeoutMs` |",
        "| D4 错误 taxonomy | 形状冻结，`code` 只追加 |",
        "| D5 可选字段语义 | 缺省即该分支 |",
        "| D6 平台名类型 | `BlengPlatform`（已知平台字面量联合 + 前向兼容字符串） |",
        "| D7 操作模型 | `begin*` / `wait` / `cancel` + 派生 await 层 |",
        "| D8 版本策略 | 开发阶段不承诺兼容 |",
        "| D9 公开包边界 | 冻结包名与入口 |",
        "",
        "签署后，任何改动本文件所列形状的 commit 都必须走解冻/评审，而不是 `snapshot-update`。",
        "",
    ]
    return "\n".join(lines)


def main(argv: list[str] | None = None) -> int:
    args = list(sys.argv[1:] if argv is None else argv)
    rendered = render()
    if "--check" in args:
        current = OUTPUT.read_text(encoding="utf-8") if OUTPUT.is_file() else ""
        if current != rendered:
            print(
                "freeze_inventory=stale: regenerate with "
                "`pixi run just binding freeze-inventory`",
                file=sys.stderr,
            )
            return 1
        print(f"freeze_inventory=fresh path={OUTPUT.relative_to(PROJECT_ROOT)}")
        return 0
    OUTPUT.write_text(rendered, encoding="utf-8")
    print(f"freeze_inventory=written path={OUTPUT.relative_to(PROJECT_ROOT)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
