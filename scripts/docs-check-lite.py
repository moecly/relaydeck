#!/usr/bin/env python3
"""Portable subset of the project docs checker used when the skill is unavailable."""

import re
import sys
from pathlib import Path


TASK_ID = re.compile(r"P\d+-\d{2,3}")
PLACEHOLDER = re.compile(r"TODO:|TBD|FIXME:|待定|待补|\{\{[A-Za-z0-9_]+\}\}")
LINK = re.compile(r"!?\[[^\]]*\]\(([^)\s]+)")


def main() -> int:
    root = Path(sys.argv[1] if len(sys.argv) > 1 else ".").resolve()
    docs = root / "docs"
    errors: list[str] = []
    warnings: list[str] = []

    def error(message: str):
        errors.append(message)

    def warn(message: str):
        warnings.append(message)

    def informational(path: Path) -> bool:
        parts = set(path.parts)
        if parts & {"reference", "guides", "operations"}:
            return True
        return path.name.endswith(("-acceptance.md", "-audit.md", "-baseline.md", "-differences.md"))

    def normative(path: Path) -> bool:
        parts = set(path.parts)
        return bool(parts & {"architecture", "plan", "specs", "workflow", "agents"}) or path.name == "README.md"

    def frontmatter(text: str) -> dict[str, str]:
        lines = text.splitlines()
        if not lines or lines[0].strip() != "---":
            return {}
        fields: dict[str, str] = {}
        for line in lines[1:]:
            if line.strip() == "---":
                break
            if ":" in line and not line.startswith((" ", "\t")):
                key, value = line.split(":", 1)
                fields[key.strip()] = value.strip()
        return fields

    files = sorted(docs.rglob("*.md"))
    for path in files:
        text = path.read_text(encoding="utf-8")
        relative = path.relative_to(root)
        if normative(path) and not informational(path):
            fields = frontmatter(text)
            for key in ("status", "owner", "last_updated"):
                if not fields.get(key):
                    error(f"{relative}: frontmatter 缺少 {key}")
            if (
                "decisions" not in path.parts
                and "TL;DR" not in "\n".join(text.splitlines()[:40])
            ):
                error(f"{relative}: 前 40 行缺少 TL;DR")
        in_fence = False
        for number, line in enumerate(text.splitlines(), 1):
            if line.lstrip().startswith("```"):
                in_fence = not in_fence
                continue
            if in_fence:
                continue
            if PLACEHOLDER.search(line):
                error(f"{relative}:{number}: 残留占位符")
        for match in LINK.finditer(text):
            target = match.group(1)
            if target.startswith(("http://", "https://", "mailto:", "#", "data:")):
                continue
            target = target.split("#", 1)[0]
            if not target:
                continue
            candidate = (path.parent / target).resolve()
            if not candidate.exists():
                candidate = (root / target).resolve()
            if not candidate.exists():
                error(f"{relative}: 断链 {target}")

    spec_ids: dict[str, Path] = {}
    adr_numbers: dict[str, Path] = {}
    for path in files:
        if path.parent.name == "specs":
            fields = frontmatter(path.read_text(encoding="utf-8"))
            spec_id = fields.get("spec_id")
            if spec_id:
                if spec_id in spec_ids:
                    error(f"重复 spec_id {spec_id}: {spec_ids[spec_id].name} / {path.name}")
                spec_ids[spec_id] = path
        if path.parent.name == "decisions" and path.name[:4].isdigit():
            number = path.name[:4]
            if number in adr_numbers:
                error(f"重复 ADR 编号 {number}: {adr_numbers[number].name} / {path.name}")
            adr_numbers[number] = path

    board = (docs / "plan/board.md").read_text(encoding="utf-8") if (docs / "plan/board.md").exists() else ""
    board_ids = set(TASK_ID.findall(board))
    milestones = docs / "plan/milestones"
    if milestones.is_dir():
        for path in milestones.glob("*.md"):
            for task_id in set(TASK_ID.findall(path.read_text(encoding="utf-8"))):
                if task_id not in board_ids:
                    error(f"{path.name}: 任务 {task_id} 未进入任务板")

    entry = root / "AGENTS.md"
    if entry.exists():
        in_fence = False
        for number, line in enumerate(entry.read_text(encoding="utf-8").splitlines(), 1):
            if line.lstrip().startswith("```"):
                in_fence = not in_fence
                continue
            if not in_fence and PLACEHOLDER.search(line):
                error(f"AGENTS.md:{number}: 残留占位符")

    for message in errors:
        print(f"错误: {message}")
    for message in warnings:
        print(f"警告: {message}")
    print(f"\n{len(errors)} 个错误，{len(warnings)} 个警告")
    return 1 if errors else 0


if __name__ == "__main__":
    raise SystemExit(main())
