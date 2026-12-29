import hashlib
import json
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


def digest(text):
    return hashlib.sha256(text.encode()).hexdigest()


class AcceptanceCli(unittest.TestCase):
    def setUp(self):
        sandbox = tempfile.TemporaryDirectory(dir=ROOT / "tests")
        self.addCleanup(sandbox.cleanup)
        root = Path(sandbox.name)
        self.script = root / "scripts" / "check_acceptance.py"
        self.script.parent.mkdir()
        shutil.copyfile(ROOT / "scripts" / self.script.name, self.script)
        self.records = root / "acceptance"
        (self.records / "evidence").mkdir(parents=True)
        for name in ("core.json", "desktop.json", "faults.json"):
            shutil.copyfile(ROOT / "acceptance" / name, self.records / name)

    def load(self, path):
        return json.loads((self.records / path).read_text(encoding="utf-8"))

    def save(self, path, value):
        (self.records / path).write_text(json.dumps(value, ensure_ascii=False), encoding="utf-8")

    def fixture(self, scope):
        manifest = json.loads((ROOT / "acceptance" / f"{scope}.json").read_text(encoding="utf-8"))
        manifest["eoc_commit"] = "a" * 40
        if scope == "desktop":
            manifest["host_commit"] = "b" * 40
        for platform, data in manifest["platforms"].items():
            data["eoc_sha256"] = digest(f"{platform}/worker")
            if scope == "core":
                data["artifacts"] = {key: digest(f"{platform}/{key}") for key in data["artifacts"]}
            else:
                data["package_sha256"] = digest(f"{platform}/package")
            data["comparisons"] = dict.fromkeys(data["comparisons"], "24.2.1")
            data["reports"] = {
                app: f"evidence/{scope}-{platform}-{app}.json" for app in data["reports"]
            }
        return manifest

    def publish(self, scope, manifest):
        identity = {k: v for k, v in manifest.items() if k not in ("platforms", "goals")}
        for platform, data in manifest["platforms"].items():
            metadata = {k: v for k, v in data.items() if k != "reports"}
            for app, path in data["reports"].items():
                output = f"evidence/{scope}-{platform}-{app}.txt"
                content = f"{scope}/{platform}/{app}"
                (self.records / output).write_bytes(content.encode())
                result = {"status": "通过", "path": output, "sha256": digest(content)}
                self.save(path, {
                    **identity,
                    **metadata,
                    "scope": scope,
                    "platform": platform,
                    "application": app,
                    "results": dict.fromkeys(manifest["goals"], result),
                })
        self.save(f"{scope}.json", manifest)

    def complete(self):
        for scope in ("core", "desktop"):
            self.publish(scope, self.fixture(scope))

    def invoke(self, *args):
        return subprocess.run(
            [sys.executable, "-B", self.script, *args],
            cwd=self.records / "evidence",
            capture_output=True,
            encoding="utf-8",
            timeout=15,
        )

    def check(self, scope, status):
        process = self.invoke(scope)
        self.assertEqual(process.returncode, 0 if status == "通过" else 1, process)
        response = json.loads(process.stdout)
        self.assertEqual(response["status"], status, response)
        return response

    def test_initial_records_are_unverified(self):
        self.check("core", "未验证")
        self.check("desktop", "未验证")

    def test_core_does_not_certify_desktop(self):
        self.publish("core", self.fixture("core"))
        self.check("core", "通过")
        self.check("desktop", "未验证")

    def test_complete_records(self):
        self.complete()
        self.check("core", "通过")
        self.check("desktop", "通过")

    def test_desktop_requires_linux_arm64(self):
        self.complete()
        desktop = self.load("desktop.json")
        desktop["platforms"].pop("linux-arm64", None)
        self.save("desktop.json", desktop)
        result = self.check("desktop", "未验证")
        self.assertEqual(result["issues"], {"desktop/linux-arm64": "未验证"})

    def test_linux_arm64_needs_all_desktop_reports_and_comparisons(self):
        self.complete()
        self.assertIn("linux-arm64", self.load("desktop.json")["platforms"])
        for group, required in (("reports", ("ElyDoc", "ElyTable", "ElyShow")),
                                ("comparisons", ("B", "C1", "C2"))):
            for key in required:
                with self.subTest(missing=key):
                    desktop = self.fixture("desktop")
                    del desktop["platforms"]["linux-arm64"][group][key]
                    self.publish("desktop", desktop)
                    result = self.check("desktop", "未验证")
                    field = key if group == "reports" else f"comparisons/{key}"
                    self.assertEqual(result["issues"], {f"desktop/linux-arm64/{field}": "未验证"})

    def test_linux_desktop_rejects_microsoft_comparisons(self):
        self.complete()
        for platform in ("linux-x86_64", "linux-arm64"):
            for key in ("M365", "M24"):
                with self.subTest(platform=platform, comparison=key):
                    desktop = self.fixture("desktop")
                    desktop["platforms"][platform]["comparisons"][key] = "16.0.1"
                    self.publish("desktop", desktop)
                    process = self.invoke("desktop")
                    self.assertEqual(process.returncode, 2)
                    self.assertIn(key, process.stderr)

    def test_missing_goal_platform_or_application(self):
        self.complete()
        for scope in ("core", "desktop"):
            for kind in ("goal", "platform", "application"):
                with self.subTest(scope=scope, missing=kind):
                    manifest = self.fixture(scope)
                    if kind == "goal":
                        manifest["goals"].remove("G04")
                    elif kind == "platform":
                        del manifest["platforms"]["macos-x86_64"]
                    else:
                        del manifest["platforms"]["macos-arm64"]["reports"]["ElyShow"]
                    self.publish(scope, manifest)
                    self.check(scope, "未验证")
            self.publish(scope, self.fixture(scope))

    def test_missing_artifact(self):
        for key in self.fixture("core")["platforms"]["linux-arm64"]["artifacts"]:
            with self.subTest(artifact=key):
                manifest = self.fixture("core")
                manifest["platforms"]["linux-arm64"]["artifacts"][key] = None
                self.publish("core", manifest)
                self.check("core", "未验证")

    def test_missing_comparison_version(self):
        self.complete()
        manifest = self.fixture("desktop")
        manifest["platforms"]["windows-x86_64"]["comparisons"]["M24"] = None
        self.publish("desktop", manifest)
        self.check("desktop", "未验证")

    def test_goal_needs_a_passing_result(self):
        self.complete()
        path = self.load("core.json")["platforms"]["macos-x86_64"]["reports"]["ElyDoc"]
        report = self.load(path)
        report["results"]["G03"]["status"] = "未通过"
        self.save(path, report)
        self.check("core", "未通过")
        del report["results"]["G03"]
        self.save(path, report)
        self.check("core", "未验证")

    def test_pass_requires_intact_evidence(self):
        self.complete()
        record = self.load("core.json")["platforms"]["linux-arm64"]["reports"]["ElyTable"]
        output = self.records / self.load(record)["results"]["G04"]["path"]
        output.write_bytes(b"changed")
        self.check("core", "未通过")
        output.unlink()
        self.check("core", "未验证")

    def test_report_cannot_certify_another_app(self):
        self.complete()
        desktop = self.load("desktop.json")
        reports = desktop["platforms"]["linux-x86_64"]["reports"]
        reports["ElyDoc"] = reports["ElyShow"]
        self.save("desktop.json", desktop)
        self.check("desktop", "未通过")

    def test_desktop_requires_accepted_binary(self):
        self.complete()
        for platform in ("windows-x86_64", "linux-arm64"):
            with self.subTest(platform=platform):
                manifest = self.fixture("desktop")
                manifest["platforms"][platform]["eoc_sha256"] = digest("linux-x86_64/worker")
                self.publish("desktop", manifest)
                result = self.check("desktop", "未通过")
                self.assertEqual(result["issues"], {f"desktop/{platform}/eoc_sha256": "未通过"})

    def test_invalid_arguments(self):
        for args in ((), ("unknown",), ("core", "desktop")):
            with self.subTest(args=args):
                self.assertEqual(self.invoke(*args).returncode, 2)

    def test_duplicate_json_key(self):
        path = self.records / "core.json"
        original = path.read_text(encoding="utf-8")
        path.write_text('{"eoc_version":"1.0",' + original.lstrip()[1:], encoding="utf-8")
        self.assertEqual(self.invoke("core").returncode, 2)

    def test_boolean_cannot_replace_report_path(self):
        self.complete()
        core = self.load("core.json")
        core["platforms"]["macos-x86_64"]["reports"]["ElyDoc"] = True
        self.save("core.json", core)
        self.assertEqual(self.invoke("core").returncode, 2)

    def proof(self, name):
        path = f"evidence/{name}.txt"
        (self.records / path).write_bytes(name.encode())
        return {"path": path, "sha256": digest(name)}

    def test_host_faults_block_only_the_switch(self):
        self.complete()
        for owner in ("host", "other", "unknown"):
            for impact in ("§14", "installation", "upgrade", "user_data"):
                with self.subTest(source=owner, impact=impact):
                    fault = {"id": "F1", "source": owner, "platform": "linux-x86_64", "impacts": [impact]}
                    self.save("faults.json", [fault])
                    report = self.check("desktop", "未通过")
                    self.assertIn("faults/F1/resolution", report["issues"])
        self.check("core", "通过")
        fault["impacts"] = []
        self.save("faults.json", [fault])
        self.check("desktop", "通过")

    def test_open_fault_and_missing_evidence_are_both_reported(self):
        fault = {"id": "F2", "source": "host", "platform": "macos-arm64", "impacts": ["upgrade"]}
        self.save("faults.json", [fault])
        result = self.check("desktop", "未通过")
        self.assertEqual(result["issues"]["desktop/host_commit"], "未验证")
        self.assertEqual(result["issues"]["faults/F2/resolution"], "未通过")

    def test_core_fault_needs_matching_regression_even_after_resolution(self):
        self.complete()
        platform = "macos-arm64"
        core = self.load("core.json")
        fault = {"id": "F3", "source": "EOC", "platform": platform, "impacts": ["user_data"]}
        self.save("faults.json", [fault])
        self.check("core", "未通过")
        fault["resolution"] = {"status": "通过", **self.proof("resolution")}
        self.save("faults.json", [fault])
        self.check("core", "未验证")
        self.check("desktop", "未验证")
        regression = {
            "id": "F3",
            "eoc_commit": core["eoc_commit"],
            "eoc_sha256": core["platforms"][platform]["eoc_sha256"],
            "result": {"status": "通过", **self.proof("regression")},
        }
        for key, value in (("id", "F4"), ("eoc_commit", "f" * 40),
                           ("eoc_sha256", digest("old")), ("result", {"status": "未通过"})):
            with self.subTest(field=key):
                self.save("faults.json", [dict(fault, regression={**regression, key: value})])
                self.check("core", "未通过")
                self.check("desktop", "未通过")
        self.save("faults.json", [dict(fault, regression=regression)])
        self.check("core", "通过")
        self.check("desktop", "通过")

    def test_comparison_exceptions_require_applicable_platform_and_evidence(self):
        self.complete()
        for platform, key, reason, expected in (
            ("windows-x86_64", "C1", "no_prior_release", "通过"),
            ("macos-x86_64", "M365", "no_native_version", "通过"),
            ("macos-x86_64", "M24", "no_native_version", "通过"),
            ("macos-arm64", "M365", "no_native_version", "未通过"),
            ("windows-x86_64", "M24", "no_native_version", "未通过"),
            ("linux-x86_64", "C2", "no_prior_release", "未通过"),
        ):
            with self.subTest(platform=platform, comparison=key):
                manifest = self.fixture("desktop")
                exemption = {"reason": reason, **self.proof("exception")}
                manifest["platforms"][platform]["comparisons"][key] = exemption
                self.publish("desktop", manifest)
                self.check("desktop", expected)
                if expected == "通过":
                    (self.records / exemption["path"]).unlink()
                    self.check("desktop", "未验证")

    def test_two_targets_cannot_share_reports(self):
        self.complete()
        core = self.load("core.json")
        desktop = self.load("desktop.json")
        platform = "macos-arm64"
        desktop["platforms"][platform]["reports"] = core["platforms"][platform]["reports"]
        self.save("desktop.json", desktop)
        self.check("desktop", "未通过")

    def test_stale_host_and_comparison_results(self):
        self.complete()
        path = self.load("desktop.json")["platforms"]["macos-arm64"]["reports"]["ElyDoc"]
        report = self.load(path)
        self.save(path, dict(report, host_commit="f" * 40))
        self.check("desktop", "未通过")
        report["comparisons"]["B"] = "2.4.0"
        self.save(path, report)
        self.check("desktop", "未通过")

    def test_missing_build_or_package_blocks_switch(self):
        self.complete()
        for field, platform in (("host_commit", None), ("eoc_commit", None),
                                ("package_sha256", "linux-x86_64"), ("package_sha256", "linux-arm64")):
            with self.subTest(field=field, platform=platform):
                manifest = self.fixture("desktop")
                target = manifest["platforms"][platform] if platform else manifest
                target[field] = None
                self.publish("desktop", manifest)
                result = self.check("desktop", "未验证")
                path = f"desktop/{platform}/{field}" if platform else f"desktop/{field}"
                self.assertEqual(result["issues"][path], "未验证")

    def test_evidence_stays_inside_the_project(self):
        self.complete()
        path = self.load("core.json")["platforms"]["macos-arm64"]["reports"]["ElyDoc"]
        report = self.load(path)
        report["results"]["G04"]["path"] = "evidence/../core.json"
        self.save(path, report)
        self.assertEqual(self.invoke("core").returncode, 2)

    def test_version_labels_do_not_count_as_versions(self):
        self.complete()
        desktop = self.fixture("desktop")
        desktop["platforms"]["windows-x86_64"]["comparisons"]["M365"] = "M365"
        self.publish("desktop", desktop)
        self.check("desktop", "未验证")

    def test_empty_raw_result_does_not_count_as_evidence(self):
        self.complete()
        path = self.load("core.json")["platforms"]["linux-x86_64"]["reports"]["ElyTable"]
        report = self.load(path)
        report["results"]["G04"].update(self.proof("zero"))
        output = self.records / report["results"]["G04"]["path"]
        for text in ("", " \r\n "):
            with self.subTest(content=text):
                output.write_bytes(text.encode())
                report["results"]["G04"]["sha256"] = digest(text)
                self.save(path, report)
                self.check("core", "未验证")

    def test_missing_fault_register_is_not_a_clean_result(self):
        self.complete()
        (self.records / "faults.json").unlink()
        self.check("core", "未验证")
        self.check("desktop", "未验证")

    def test_invalid_record_identifies_the_source(self):
        self.complete()
        self.save("faults.json", [{"id": "F1", "source": "EOC", "impacts": ["upgrade"]}])
        process = self.invoke("desktop")
        self.assertEqual(process.returncode, 2)
        self.assertIn("acceptance/faults.json", process.stderr)
        self.assertIn("F1", process.stderr)
        self.assertNotIn("Traceback", process.stderr)

    def test_desktop_requires_the_same_core_revision(self):
        self.complete()
        desktop = self.fixture("desktop")
        desktop["eoc_commit"] = "c" * 40
        self.publish("desktop", desktop)
        self.check("desktop", "未通过")

    def test_unrelated_binary_hash_cannot_certify_core(self):
        core = self.fixture("core")
        core["platforms"]["linux-arm64"]["eoc_sha256"] = digest("unrelated")
        self.publish("core", core)
        self.check("core", "未通过")
