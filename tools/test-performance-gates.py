#!/usr/bin/env python3
"""Exercise the performance gates' failure paths without building the shell."""

import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent.parent


# Stands in for cargo and, through links named after the package and target, for
# the test binaries it would build. Every call is appended to CALLS.
STUB = '''#!/usr/bin/env python3
import json
import os
from pathlib import Path
import sys

case = os.environ["GATE_CASE"]
program = Path(sys.argv[0])
arguments = sys.argv[1:]
with open(os.environ["CALLS"], "a") as calls:
    calls.write(json.dumps({"program": program.name, "arguments": arguments, "directory": os.getcwd(),
                            "verify": os.environ.get("MESH_VERIFY_RETAINED")}) + "\\n")

if program.name == "cargo":
    if case == "missing-artifact":
        sys.exit(0)
    root = Path(os.environ["REPOSITORY"])
    names = {}
    for manifest in root.glob("crates/**/Cargo.toml"):
        names[next(line.split('"')[1] for line in manifest.read_text().splitlines() if line.startswith("name = "))] = manifest
    packages = [argument.split("=", 1)[1] for argument in arguments if argument.startswith("--package=")]
    targets = [(package, "lib", package.replace("-", "_")) for package in packages]
    targets += [("mesh-core-render", "test", arguments[index + 1])
                for index, argument in enumerate(arguments) if argument == "--test"]
    for package, kind, target in targets:
        if case == "build-failure" and package == "mesh-core-frontend-runtime":
            continue
        executable = program.parent / f"bin-{package}-{kind}"
        executable.symlink_to(program)
        artifact = {"reason": "compiler-artifact", "manifest_path": str(names[package]),
                    "target": {"kind": [kind], "name": target}, "profile": {"test": True}, "executable": str(executable)}
        print(json.dumps(artifact))
        print(json.dumps({**artifact, "profile": {"test": False}, "executable": None}))
    print(json.dumps({"reason": "build-finished", "success": case != "build-failure"}))
    sys.exit(case == "build-failure")

names = {
    "d9_navigation_updates": [("hover_p90_ms", 1), ("service_update_p90_ms", 1)],
    "d9_popover_open": [("popover_open_p90_ms", 1)],
    "d9_theme_switch": [("theme_switch_p90_ms", 1)],
    "d9_coalesced_reload_wakeup_profile": [("idle_wakeups_per_minute", 30)],
    "d9_settings_scroll_frame_gate": [("scroll_p90_ms", 1)],
    "d9_glass_dashboard_open": [("glass_dashboard_open_p90_ms", 1)],
    "d9_glass_dock_animation": [("glass_dock_frame_p90_ms", 1)],
    "d9_glass_bar_clock_tick": [("glass_clock_tick_p90_ms", 1)],
}
if case == "test-failure":
    sys.exit(1)
for argument in arguments:
    for metric, value in names.get(argument, []):
        if metric == "hover_p90_ms":
            if case == "missing":
                continue
            if case == "over-budget":
                value = 1000
            if case == "invalid":
                value = "NaN"
        line = f"MESH_PERF metric=d9_{metric} value={value}"
        print(("test workload ... " if case == "harness-prefix" else "") + line)
        if case == "duplicate" and metric == "hover_p90_ms":
            print(line)
missing = {"missing-benchmark": "watcher_idle_wait_profile", "missing-test": "scene_cache_"}.get(case)
print(f"test result: ok. {0 if missing in arguments else 1} passed; 0 failed;")
'''


def run_performance_gate(*arguments, case="pass", baseline=None, **variables):
    """Returns the finished process and the calls the stub received."""
    with tempfile.TemporaryDirectory() as directory:
        cargo = Path(directory) / "cargo"
        cargo.write_text(STUB)
        cargo.chmod(0o755)
        calls = Path(directory) / "calls"
        calls.touch()
        path = Path(directory) / "baseline.tsv"
        path.write_text(baseline if baseline is not None else (ROOT / "config/performance-baseline.tsv").read_text())
        environment = dict(
            os.environ, PATH=directory + os.pathsep + os.environ["PATH"], GATE_CASE=case, CALLS=str(calls),
            REPOSITORY=str(ROOT), MESH_PERF_BASELINE=str(path), MESH_PERF_MIN_FREE_GB="0")
        environment.update(variables)
        result = subprocess.run([str(ROOT / "tools/check-performance"), *arguments],
                                env=environment, capture_output=True, text=True, check=False)
        return result, [json.loads(line) for line in calls.read_text().splitlines()]


class WorkloadGates(unittest.TestCase):
    def run_gate(self, case="pass", baseline=None):
        return run_performance_gate("--workloads-only", case=case, baseline=baseline)[0]

    def test_complete_measurements_pass(self):
        result = self.run_gate()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(result.stdout.count(" PASS"), 9)

    def test_harness_prefix_preserves_measurements(self):
        result = self.run_gate("harness-prefix")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_every_failing_workload_is_reported(self):
        result = self.run_gate("test-failure")
        self.assertEqual(result.stderr.count("performance gate: failed: d9_"), 8, result.stderr)

    def test_bad_measurements_fail(self):
        for case in ["missing", "duplicate", "invalid", "over-budget", "test-failure", "build-failure", "missing-artifact"]:
            with self.subTest(case=case):
                self.assertNotEqual(self.run_gate(case).returncode, 0)

    def test_missing_budget_fails(self):
        self.assertNotEqual(self.run_gate(baseline="# no budgets\n").returncode, 0)


class FullGate(unittest.TestCase):
    def run_gate(self, case):
        return run_performance_gate(case=case)[0]

    def test_one_build_serves_every_gate(self):
        for arguments in [(), ("--workloads-only",)]:
            with self.subTest(arguments=arguments):
                result, calls = run_performance_gate(*arguments)
                self.assertNotIn("performance gate: failed:", result.stderr)
                builds = [call["arguments"] for call in calls if call["program"] == "cargo"]
                self.assertEqual(len(builds), 1)
                self.assertIn("--no-run", builds[0])
                self.assertEqual(builds[0][builds[0].index("--features") + 1],
                                 "mesh-core-frontend-runtime/test-support,mesh-core-shell/allocation-profiling")

    def test_gates_run_as_cargo_test_would_run_them(self):
        _, calls = run_performance_gate()
        ran = {call["arguments"][0]: call for call in calls if call["program"] != "cargo" and call["arguments"]}
        scene = ran["scene_cache_"]
        self.assertEqual(scene["program"], "bin-mesh-core-render-lib")
        self.assertEqual(scene["directory"], str(ROOT / "crates/core/frontend/render"))
        self.assertIsNone(scene["verify"])
        self.assertEqual(ran["geometry_patch_frames_scale_with_the_change"]["verify"], "1")
        benchmark = ran["watcher_idle_wait_profile"]
        self.assertEqual(benchmark["program"], "bin-mesh-core-shell-lib")
        self.assertEqual(benchmark["arguments"][1:], ["--ignored", "--nocapture", "--test-threads=1"])
        self.assertIn("bin-mesh-core-render-test", [call["program"] for call in calls])

    def test_a_package_that_does_not_build_leaves_the_other_gates_running(self):
        result, calls = run_performance_gate(case="build-failure")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("performance gate: failed: build_test_binaries", result.stderr)
        self.assertIn("no test binary was built for mesh-core-frontend-runtime/lib", result.stdout)
        self.assertRegex(result.stderr, "failed: run_tests mesh-core-frontend-runtime keyed_list_")
        self.assertNotRegex(result.stderr, "failed: run_(tests|benchmark) mesh-core-(render|elements|shell)")
        self.assertIn("bin-mesh-core-elements-lib", [call["program"] for call in calls])

    def test_a_full_disk_stops_the_run_before_the_build(self):
        result, calls = run_performance_gate(MESH_PERF_MIN_FREE_GB="100000000")
        self.assertEqual(result.returncode, 1)
        self.assertIn("GB free", result.stderr)
        self.assertIn("MESH_PERF_MIN_FREE_GB", result.stderr)
        self.assertEqual(calls, [])

    def test_the_free_space_setting_must_be_a_number(self):
        result, calls = run_performance_gate(MESH_PERF_MIN_FREE_GB="lots")
        self.assertEqual(result.returncode, 2)
        self.assertEqual(calls, [])

    def test_a_filter_that_runs_no_test_fails(self):
        self.assertNotIn("no test ran", self.run_gate("pass").stderr)
        for case, name in [("missing-benchmark", "watcher_idle_wait_profile"), ("missing-test", "scene_cache_")]:
            with self.subTest(case=case):
                result = self.run_gate(case)
                self.assertRegex(result.stderr, f"performance gate: no test ran for: .*{name}")
                self.assertRegex(result.stderr, f"performance gate: failed: .*{name}")

    def test_every_listed_benchmark_and_metric_exists(self):
        source = "\n".join(path.read_text() for path in (ROOT / "crates").rglob("*.rs"))
        source = re.sub(r"^\s*//.*$", "", source, flags=re.MULTILINE)
        gate = (ROOT / "tools/check-performance").read_text()
        benchmarks = re.findall(r"^  check run_benchmark \S+ (\S+)", gate, re.MULTILINE)
        self.assertTrue(benchmarks)
        for name in benchmarks:
            with self.subTest(benchmark=name):
                self.assertRegex(source, rf"fn \w*{name}")
        for line in (ROOT / "config/performance-baseline.tsv").read_text().splitlines():
            if line and not line.startswith("#"):
                metric = line.split()[0]
                with self.subTest(metric=metric):
                    self.assertRegex(source, rf"\b{metric}\b")


class GpuWorkloadGates(unittest.TestCase):
    def run_gate(self, case):
        with tempfile.TemporaryDirectory() as directory:
            cargo = Path(directory) / "cargo"
            cargo.write_text('''#!/usr/bin/env python3
import json
import os
import sys
case = os.environ["GATE_CASE"]
assert os.environ.get("MESH_REQUIRE_GPU") == "1"
if "--no-run" in sys.argv:
    if case == "build-failure":
        sys.exit(1)
    if case != "missing-artifact":
        print(json.dumps({"reason": "compiler-artifact", "target": {"name": "mesh_core_render"}, "profile": {"test": True}, "executable": os.path.abspath(sys.argv[0])}))
    sys.exit(0)
if case == "test-failure":
    sys.exit(1)
assert "--exact" in sys.argv and "--ignored" in sys.argv
assert any(name in sys.argv for name in ["gpu::tests::frame_cost::gpu_workload_visual_match_gate", "gpu::tests::frame_cost::gpu_workload_frame_cost_gate"])
print("test result: ok. " + ("0" if case == "zero-tests" else "1") + " passed; 0 failed;")
''')
            cargo.chmod(0o755)
            environment = dict(os.environ, PATH=directory + os.pathsep + os.environ["PATH"], GATE_CASE=case)
            return subprocess.run([str(ROOT / "tools/check-gpu-performance")], env=environment, capture_output=True, text=True, check=False)

    def test_required_gpu_gates_execute(self):
        result = self.run_gate("pass")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(result.stdout.count("1 passed;"), 2)

    def test_missing_or_failed_gates_fail(self):
        for case in ["build-failure", "missing-artifact", "test-failure", "zero-tests"]:
            with self.subTest(case=case):
                self.assertNotEqual(self.run_gate(case).returncode, 0)


if __name__ == "__main__":
    unittest.main()
