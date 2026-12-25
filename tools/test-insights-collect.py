#!/usr/bin/env python3
"""Check the modern-insights collector's history arithmetic."""

import collections
import datetime as dt
import importlib.util
from pathlib import Path
import sys
import unittest

sys.dont_write_bytecode = True

SOURCE = Path(__file__).resolve().parent.parent / "modules/backend/modern-insights/src/collect.py"
spec = importlib.util.spec_from_file_location("collect", SOURCE)
collect = importlib.util.module_from_spec(spec)
spec.loader.exec_module(collect)


def at(text):
    return dt.datetime.fromisoformat(text)


class History(unittest.TestCase):
    def test_seven_weeks_of_days_end_today_and_missing_days_are_zero(self):
        hours = {"2026-12-25T09": {"kitty": 600}, "2026-12-25T23": {"firefox": 60},
                 "2026-12-23T10": {"kitty": 30}, "2026-11-07T00": {"kitty": 5}, "2026-11-06T23": {"kitty": 9}}
        result = collect.history(hours, at("2026-12-25T23:30:00"), None)
        self.assertEqual(result["day"], "2026-12-25")
        self.assertEqual(len(result["seconds"]), 49)
        self.assertEqual(result["seconds"][-3:], [30, 0, 660])
        self.assertEqual(result["seconds"][0], 5)
        self.assertEqual(sum(result["seconds"]), 695)
        self.assertEqual(result["commits"], [])

    def test_the_day_changes_at_local_midnight(self):
        hours = {"2026-12-25T23": {"kitty": 100}}
        before = collect.history(hours, at("2026-12-25T23:59:59"), None)
        after = collect.history(hours, at("2026-12-26T00:00:01"), None)
        self.assertEqual((before["day"], before["seconds"][-1]), ("2026-12-25", 100))
        self.assertEqual((after["day"], after["seconds"][-2:]), ("2026-12-26", [100, 0]))

    def test_commits_align_with_the_same_days(self):
        days = collections.Counter({dt.date(2026, 12, 25): 3, dt.date(2026, 11, 7): 1, dt.date(2026, 11, 6): 8})
        result = collect.history({}, at("2026-12-25T08:00:00"), days)
        self.assertEqual(len(result["commits"]), 49)
        self.assertEqual((result["commits"][0], result["commits"][-1], sum(result["commits"])), (1, 3, 4))

    def test_time_across_an_hour_or_midnight_is_split(self):
        hours = {}
        collect.credit(hours, at("2026-12-26T00:00:10"), 30, "kitty")
        self.assertEqual(hours, {"2026-12-25T23": {"kitty": 20}, "2026-12-26T00": {"kitty": 10}})
        collect.credit(hours, at("2026-12-26T00:00:40"), 15, "kitty")
        collect.credit(hours, at("2026-12-26T01:00:00"), 15, "mpv")
        self.assertEqual(hours["2026-12-26T00"], {"kitty": 25, "mpv": 15})
        self.assertNotIn("2026-12-26T01", hours)

    def test_pruning_keeps_exactly_the_reported_days(self):
        hours = {"2026-11-07T00": {"a": 1}, "2026-11-06T23": {"a": 1}, "2026-12-25T10": {"a": 1}}
        kept = collect.prune(hours, dt.date(2026, 12, 25))
        self.assertEqual(sorted(kept), ["2026-11-07T00", "2026-12-25T10"])

    def test_a_stored_thirty_day_history_is_kept_and_damage_is_dropped(self):
        raw = {"2026-11-26T10": {"kitty": 40, "bad": -3, "float": 1.5, "flag": True}, "2026-12-25T10": {"kitty": 5},
               "yesterday": {"kitty": 9}, "2026-12-24T10": ["kitty"], "2026-12-24T11": {},
               "2026-12-24T12:30:00+01:00": {"kitty": 1}}
        hours = collect.stored(raw)
        self.assertEqual(hours, {"2026-11-26T10": {"kitty": 40}, "2026-12-25T10": {"kitty": 5}})
        self.assertEqual(collect.stored(["not", "a", "map"]), {})
        self.assertEqual(sum(collect.history(hours, at("2026-12-25T12:00:00"), None)["seconds"]), 45)


if __name__ == "__main__":
    unittest.main()
