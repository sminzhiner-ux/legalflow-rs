"""Сверка прямых связей Cargo с утверждённой картой. Python 3.11+, без сборки."""

import json
import os
import subprocess
import sys
import tomllib
from graphlib import CycleError, TopologicalSorter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index"
# Допустимое направление ещё не даёт разрешения на конкретную связь.
LAYERS = {
    "app": {"domain", "usecase", "adapter"},
    "adapter": {"domain", "usecase"},
    "usecase": {"domain"},
    "domain": {"domain"},
}


def dependency_errors(metadata, policy):
    root = Path(metadata["workspace_root"]).resolve()
    members = set(metadata["workspace_members"])
    packages = [p for p in metadata["packages"] if p["id"] in members]
    names = {p["name"] for p in packages}
    if len(names) != len(packages):
        yield "Имена пакетов рабочего пространства должны быть уникальны"
        return
    for name in sorted(names - policy.keys()):
        yield f"{name} не зарегистрирован в tools/architecture.toml"
    for name in sorted(policy.keys() - names):
        yield f"{name} отсутствует в рабочем пространстве Cargo"

    graph = TopologicalSorter()
    paths = {p["name"]: Path(p["manifest_path"]).resolve().parent for p in packages}
    for package in packages:
        name = package["name"]
        if name not in policy:
            continue
        rule = policy[name]
        layer = rule["layer"]
        if layer not in LAYERS:
            yield f"{name} имеет неизвестный слой {layer!r}"
            continue
        if not paths[name].is_relative_to(root) or paths[name] != root / rule["path"]:
            yield f"{name} должен располагаться в {rule['path']!r}"

        local, external = set(), set()
        for dep in package["dependencies"]:
            # Cargo сообщает фактическое имя пакета отдельно от псевдонима rename.
            target = dep["name"]
            if dep.get("path"):
                if paths.get(target) != Path(dep["path"]).resolve():
                    yield f"{name} -> {target} ведёт за пределы зарегистрированных пакетов"
                    continue
                local.add(target)
                if target in policy and policy[target]["layer"] not in LAYERS[layer]:
                    yield f"{name} -> {target} нарушает направление зависимостей слоя {layer}"
            elif dep["source"] == CRATES_IO and target not in names:
                external.add(target)
            else:
                yield f"{name} -> {target} использует недопустимый источник пакета"

        graph.add(name, *sorted(local))
        for key, actual in (("local", local), ("external", external)):
            allowed = set(rule[key])
            for target in sorted(actual - allowed):
                yield f"{name} -> {target} отсутствует в списке разрешённых связей ({key})"
            for target in sorted(allowed - actual):
                yield f"{name} -> {target} больше не используется, уберите разрешение ({key})"

    try:
        graph.prepare()
    except CycleError as exc:
        yield "Циклическая зависимость " + " -> ".join(exc.args[1])


def size_advice(lines):
    if lines > 800:
        return "Нужна архитектурная проверка границ модуля"
    if lines > 500:
        return "Обоснуйте размер файла в предложении о слиянии"
    if lines > 300:
        return "Проверьте, решает ли файл одну задачу"
    return None


def size_warnings(policy):
    for rule in policy.values():
        for path in sorted((ROOT / rule["path"] / "src").rglob("*.rs")):
            lines = path.read_text(encoding="utf-8").splitlines()
            if lines and lines[0].startswith("// @generated"):
                continue
            if advice := size_advice(len(lines)):
                yield f"{path.relative_to(ROOT).as_posix()!r} ({len(lines)} строк). {advice}"


def main():
    policy = tomllib.loads((ROOT / "tools/architecture.toml").read_text(encoding="utf-8"))
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1", "--no-deps", "--locked", "--offline"],
        cwd=ROOT,
    ))
    errors = list(dependency_errors(metadata, policy))
    if errors:
        for error in errors:
            print("Ошибка.", error, file=sys.stderr)
        return 1
    print(f"Связи проверены. Пакетов в рабочем пространстве {len(policy)}.")
    for warning in size_warnings(policy):
        if os.environ.get("GITHUB_ACTIONS") == "true":
            print("::warning::" + warning.replace("%", "%25"))
        else:
            print("Предупреждение.", warning)
    return 0


if __name__ == "__main__":
    sys.exit(main())
