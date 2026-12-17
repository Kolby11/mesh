#!/usr/bin/env python3
"""Regression checks for session reports: node counts, stage timing
separation, CPU availability and window slicing."""
import collections
import pathlib
import runpy
import tempfile
import unittest

REPORT = runpy.run_path(str(pathlib.Path(__file__).with_name("profile-report")), run_name="profile_report_test")


class NodeVisitReportTests(unittest.TestCase):
    def test_counts_are_grouped_by_surface_without_becoming_timing_samples(self):
        lines = [
            '2026-10-21T12:00:00.000000Z DEBUG mesh_profiling: frame node visits surface="dock" pass="animation_sample" node_visits=2',
            '2026-10-21T12:00:00.000001Z DEBUG mesh_profiling: frame node visits surface="dock" pass="animation_sample" node_visits=4',
            '2026-10-21T12:00:00.000002Z DEBUG mesh_profiling: frame node visits surface="dashboard" pass="animation_sample" node_visits=0',
            '2026-10-21T12:00:00.000003Z DEBUG mesh_profiling: profiling sample stage="total_surface_render" duration_us=500 surface="dock" trigger="paint"',
        ]
        with tempfile.TemporaryDirectory() as directory:
            log = pathlib.Path(directory) / "activity.log"
            log.write_text("\n".join(lines) + "\n")
            _, stages, _ = REPORT["read_log"](log)
        timestamp = stages[0][0]
        segments = [{"start": timestamp - 1, "end": timestamp + 1,
                     "surfaces": collections.Counter(), "events": 0}]
        output = []
        REPORT["report_segment"](segments, REPORT["Timeline"]([], stages), 499, 10, output, "test")
        rendered = "\n".join(output)
        self.assertIn("| dock | animation_sample | 2 | 6 | 3.0 | 4 |", rendered)
        self.assertIn("| dashboard | animation_sample | 1 | 0 | 0.0 | 0 |", rendered)
        self.assertIn("| total_surface_render [paint] | 1 |", rendered)
        self.assertIn("(1 surface renders,", rendered)
        self.assertNotIn("| ? |", rendered)



class CpuAvailabilityTests(unittest.TestCase):
    def test_a_failed_decode_reports_its_reason(self):
        with tempfile.TemporaryDirectory() as directory:
            perf = pathlib.Path(directory) / "perf"
            perf.write_text("#!/bin/sh\necho 'failed to open perf.data: corrupt' >&2\nexit 2\n")
            perf.chmod(0o755)
            import os
            path = os.environ["PATH"]
            os.environ["PATH"] = f"{directory}:{path}"
            try:
                samples, reason = REPORT["read_perf"]("perf.data", False)
                frequency = REPORT["perf_frequency"]("perf.data")
            finally:
                os.environ["PATH"] = path
        self.assertEqual(samples, [])
        self.assertEqual(reason, "perf script exited with status 2: failed to open perf.data: corrupt")
        self.assertIsNone(frequency)

    def test_unmeasured_windows_read_not_measured(self):
        segments = [{"start": 0.0, "end": 1.0, "surfaces": collections.Counter(), "events": 0}]
        output = []
        REPORT["report_segment"](segments, REPORT["Timeline"]([], []), None, 10, output, "idle")
        self.assertIn("CPU not measured", output[0])
        self.assertEqual(REPORT["cpu_percent"](10, None, 1.0), "n/a")


class WindowSliceTests(unittest.TestCase):
    def test_slices_match_a_scan_of_every_sample(self):
        samples = [{"t": t / 10, "comm": "mesh", "stack": []} for t in range(100)]
        stages = [(t / 7, {"stage": "layout"}) for t in range(70)]
        index = REPORT["Timeline"](list(reversed(samples)), stages)
        segs = [{"start": 1.0, "end": 2.5}, {"start": 2.0, "end": 3.0}, {"start": 7.05, "end": 7.3}]
        inside = lambda t: any(seg["start"] <= t < seg["end"] for seg in segs)
        self.assertEqual([s["t"] for s in index.samples_in(segs)],
                         [s["t"] for s in samples if inside(s["t"])])
        self.assertEqual(len(index.stages_in(segs)), sum(1 for t, _ in stages if inside(t)))


if __name__ == "__main__":
    unittest.main()
