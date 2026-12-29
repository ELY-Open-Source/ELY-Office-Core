import hashlib
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1] / "acceptance"
PASS, MISSING, FAIL = "通过", "未验证", "未通过"
GOALS = {
    "core": ("G02", "G03", "G04", "G05", "§3"),
    "desktop": ("G01", "G02", "G03", "G04", "§14"),
}
DESKTOP = ("windows-x86_64", "macos-arm64", "macos-x86_64", "linux-x86_64")
CORE = (*DESKTOP, "linux-arm64")
APPS = ("ElyDoc", "ElyTable", "ElyShow")
ARTIFACTS = ("dynamic_library", "static_library", "worker", "sdk", "cli", "test_host")


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate_key={key}")
        result[key] = value
    return result


def reject_constant(value):
    raise ValueError(value)


def read_json(path):
    return json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=unique_object,
                      parse_constant=reject_constant)


def fields(value, keys, location):
    if not isinstance(value, dict):
        raise ValueError(f"{location} type={type(value).__name__}")
    extra = value.keys() - set(keys)
    if extra:
        raise ValueError(f"{location} unknown={sorted(extra)}")
    return value


def digest(value, length=64):
    return (isinstance(value, str) and len(value) == length and value != "0" * length
            and re.fullmatch("[0-9a-f]+", value) is not None)


def evidence_file(name):
    if name is None or name == "":
        return None
    if not isinstance(name, str):
        raise ValueError(f"path type={type(name).__name__}")
    path = (ROOT / name).resolve()
    if Path(name).anchor or not path.is_relative_to(ROOT / "evidence"):
        raise ValueError(f"path={name}")
    if not path.is_file() or not path.stat().st_size:
        return None
    return path


def proof(entry):
    path = evidence_file(entry.get("path"))
    if path is None or not digest(entry.get("sha256")):
        return MISSING
    checksum = hashlib.sha256()
    has_data = False
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            checksum.update(block)
            has_data = has_data or bool(block.strip())
    if not has_data:
        return MISSING
    return PASS if checksum.hexdigest() == entry["sha256"] else FAIL


def outcome(entry):
    if entry is None:
        return MISSING
    fields(entry, ("status", "path", "sha256"), "result")
    status = entry.get("status", MISSING)
    if status not in (PASS, MISSING, FAIL):
        raise ValueError(f"status={status}")
    return proof(entry) if status == PASS else status


def comparison(value, key, platform):
    if isinstance(value, dict):
        if key == "C1":
            reason = "no_prior_release"
        elif platform == "macos-x86_64" and key in ("M365", "M24"):
            reason = "no_native_version"
        else:
            return FAIL
        fields(value, ("reason", "path", "sha256"), key)
        if value.get("reason") != reason:
            return FAIL
        return proof(value)
    if value is None or value == "":
        return MISSING
    if not isinstance(value, str):
        raise ValueError(f"{key} type={type(value).__name__}")
    version = re.fullmatch(r"v?[0-9]+(?:\.[0-9]+)+(?:[-+][0-9a-zA-Z.+-]+)?", value)
    return PASS if version or (key in ("C", "C1", "C2") and digest(value, 40)) else MISSING


def check_report(name, expected, goals, prefix, issues):
    path = evidence_file(name)
    if path is None:
        issues[prefix] = MISSING
        return
    try:
        report = read_json(path)
    except ValueError as error:
        raise ValueError(f"{name} {error}") from error
    scope = report.get("scope") if isinstance(report, dict) else None
    if scope in ("core", "desktop") and scope != expected["scope"]:
        issues[f"{prefix}/scope"] = FAIL
        return
    fields(report, (*expected, "results"), name)
    for field, value in expected.items():
        other = report.get(field)
        if other is None:
            issues[f"{prefix}/{field}"] = MISSING
        elif other != value:
            issues[f"{prefix}/{field}"] = FAIL
    results = fields(report.get("results", {}), goals, name)
    for goal in goals:
        status = outcome(results.get(goal))
        if status != PASS:
            issues[f"{prefix}/{goal}"] = status


def check_platform(scope, platform, build, target, issues):
    prefix = f"{scope}/{platform}"
    is_core = scope == "core"
    artifact_key = "artifacts" if is_core else "package_sha256"
    fields(target, ("eoc_sha256", "comparisons", "reports", artifact_key), prefix)
    fingerprint = target.get("eoc_sha256")
    if not digest(fingerprint):
        issues[f"{prefix}/eoc_sha256"] = MISSING
    if is_core:
        artifacts = fields(target.get("artifacts", {}), ARTIFACTS, prefix)
        for key in ARTIFACTS:
            if not digest(artifacts.get(key)):
                issues[f"{prefix}/artifacts/{key}"] = MISSING
        binaries = [artifacts.get(k) for k in ("dynamic_library", "static_library", "worker")]
        if digest(fingerprint) and all(map(digest, binaries)) and fingerprint not in binaries:
            issues[f"{prefix}/eoc_sha256"] = FAIL
        baselines = ["B", "C"]
    else:
        if not digest(target.get("package_sha256")):
            issues[f"{prefix}/package_sha256"] = MISSING
        baselines = ["B", "C1", "C2"]
        if platform != "linux-x86_64":
            baselines.extend(("M365", "M24"))
    comparisons = fields(target.get("comparisons", {}), baselines, prefix)
    for key in baselines:
        status = comparison(comparisons.get(key), key, platform)
        if status != PASS:
            issues[f"{prefix}/comparisons/{key}"] = status
    reports = fields(target.get("reports", {}), APPS, prefix)
    identity = dict(build, scope=scope, platform=platform, eoc_sha256=fingerprint,
                    comparisons=comparisons, **{artifact_key: target.get(artifact_key)})
    for app in APPS:
        check_report(reports.get(app), dict(identity, application=app),
                     GOALS[scope], f"{prefix}/{app}", issues)


def check_record(scope, record, issues):
    builds = ["eoc_version", "eoc_commit"]
    if scope == "desktop":
        builds.append("host_commit")
    fields(record, (*builds, "platforms", "goals"), scope)
    build = {key: record.get(key) for key in builds}
    for field, value in build.items():
        if value is None or value == "":
            issues[f"{scope}/{field}"] = MISSING
        elif not (value == "1.0" if field == "eoc_version" else digest(value, 40)):
            issues[f"{scope}/{field}"] = FAIL
    goals = record.get("goals", [])
    if not isinstance(goals, list) or any(g not in GOALS[scope] for g in goals) or len(set(goals)) != len(goals):
        raise ValueError(f"{scope}/goals")
    for goal in GOALS[scope]:
        if goal not in goals:
            issues[f"{scope}/{goal}"] = MISSING
    platforms = CORE if scope == "core" else DESKTOP
    targets = fields(record.get("platforms", {}), platforms, scope)
    for platform in platforms:
        if platform not in targets:
            issues[f"{scope}/{platform}"] = MISSING
        else:
            check_platform(scope, platform, build, targets[platform], issues)


def match_core(core, desktop, issues):
    for field in ("eoc_version", "eoc_commit"):
        if core.get(field) and desktop.get(field) and core[field] != desktop[field]:
            issues[f"desktop/{field}"] = FAIL
    for platform in DESKTOP:
        accepted = core.get("platforms", {}).get(platform, {}).get("eoc_sha256")
        installed = desktop.get("platforms", {}).get(platform, {}).get("eoc_sha256")
        if accepted and installed and accepted != installed:
            issues[f"desktop/{platform}/eoc_sha256"] = FAIL


def check_faults(scope, faults, core, issues):
    if not isinstance(faults, list):
        raise ValueError("faults")
    seen = set()
    for fault in faults:
        fields(fault, ("id", "source", "impacts", "platform", "resolution", "regression"), "fault")
        key = fault.get("id")
        if not isinstance(key, str) or not key.strip() or key in seen:
            raise ValueError(f"fault.id={key}")
        seen.add(key)
        prefix = f"faults/{key}"
        platform = fault.get("platform")
        source = fault.get("source")
        impacts = fault.get("impacts")
        if platform not in CORE or source not in ("EOC", "host", "other", "unknown"):
            raise ValueError(f"{prefix}/source,platform")
        if not isinstance(impacts, list) or any(
            effect not in ("§14", "installation", "upgrade", "user_data") for effect in impacts
        ):
            raise ValueError(f"{prefix}/impacts")
        if source != "EOC" and (scope == "core" or not impacts):
            continue
        resolution = fault.get("resolution")
        status = FAIL if resolution is None else outcome(resolution)
        if status != PASS:
            issues[f"{prefix}/resolution"] = status
        if source != "EOC":
            continue
        regression = fault.get("regression")
        if regression is None:
            issues[f"{prefix}/regression"] = MISSING
            continue
        fields(regression, ("id", "eoc_commit", "eoc_sha256", "result"), prefix)
        target = core.get("platforms", {}).get(platform, {})
        if (regression.get("id") != key or regression.get("eoc_commit") != core.get("eoc_commit")
                or regression.get("eoc_sha256") != target.get("eoc_sha256")):
            issues[f"{prefix}/regression"] = FAIL
        else:
            status = outcome(regression.get("result"))
            if status != PASS:
                issues[f"{prefix}/regression"] = status


def main():
    if len(sys.argv) != 2 or sys.argv[1] not in GOALS:
        print("参数错误，请运行 python -B scripts/check_acceptance.py core 或 python -B scripts/check_acceptance.py desktop",
              file=sys.stderr)
        return 2
    scope = sys.argv[1]
    issues = {}
    core = {}
    required = ("core", "desktop", "faults") if scope == "desktop" else ("core", "faults")
    for name in required:
        path = f"acceptance/{name}.json"
        source = ROOT / f"{name}.json"
        try:
            if not source.is_file():
                issues[name] = MISSING
                continue
            record = read_json(source)
            if name == "faults":
                check_faults(scope, record, core, issues)
                continue
            check_record(name, record, issues)
            if name == "core":
                core = record
            else:
                match_core(core, record, issues)
        except (OSError, ValueError, RecursionError) as reason:
            print(f"验收记录 {path} 无法解析或格式不合法，原因 {reason}", file=sys.stderr)
            return 2
    status = FAIL if FAIL in issues.values() else MISSING if issues else PASS
    print(json.dumps({"scope": scope, "status": status, "issues": issues}, ensure_ascii=False, indent=2))
    return 0 if status == PASS else 1


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    sys.stderr.reconfigure(encoding="utf-8")
    sys.exit(main())
