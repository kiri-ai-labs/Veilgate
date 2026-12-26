import json
import math
import unittest

from compare import MODES, critical_review_items
from review_issues import digest
from ticket_release_gate import cloud_baseline, load_trials, project_cost, quality, reviewed_evidence


class TicketReleaseGateTests(unittest.TestCase):
    def setUp(self):
        self.fixture = {
            "split": "heldout",
            "cases": [{
                "id": "ticket-1",
                "ticket": "請通知我付款進度",
                "expected": {
                    "ticket": "VG-1", "issue": "付款進度",
                    "state": "open", "next_action": "check_payment",
                },
            }],
        }
        self.fixture_bytes = json.dumps(self.fixture).encode()
        self.report = {
            "dataset_sha256": digest(self.fixture_bytes),
            "dataset_split": "heldout",
            "fixture_kind": "ticket",
            "repeats_per_mode_and_case": 2,
            "requests": [
                {
                    "case": "ticket-1", "repeat": repeat, "mode": mode,
                    "critical_review_id": f"{repeat}-{mode}",
                    "outcome": "failed" if repeat == 0 and mode == "auto" else "success",
                    "usable_summary": repeat != 0 or mode != "auto",
                }
                for repeat in range(2) for mode in MODES
            ],
        }

    def trials(self):
        return load_trials(self.fixture, self.fixture_bytes, self.report)

    def test_critical_packet_keeps_routing_and_answers_separate(self):
        _, rows = self.trials()
        row_list = list(rows.values())
        row_list[0]["answer"] = "已收到付款"
        packet = critical_review_items(row_list, self.fixture["cases"])
        self.assertEqual(len({item["id"] for item in packet}), len(row_list))
        self.assertTrue(all("mode" not in item and item["critical_findings"] is None for item in packet))
        self.assertTrue(all("answer" not in row for row in row_list))
        self.assertIn("已收到付款", [item["answer"] for item in packet])

    def test_cloud_baseline_requires_primary_completion_and_rejects_fallbacks(self):
        ids, rows = self.trials()
        primary = rows["ticket-1", 0, "cloud"]
        repeated = rows["ticket-1", 1, "cloud"]
        primary.update(outcome="failed", provider=None)
        repeated.update(provider="cloud")
        self.assertEqual(cloud_baseline(ids, rows, 0.95), (0.0, False))
        primary.update(outcome="success", provider="cloud")
        self.assertEqual(cloud_baseline(ids, rows, 0.95), (1.0, True))
        repeated.update(provider="local")
        self.assertEqual(cloud_baseline(ids, rows, 0.95), (1.0, False))

    def test_failed_trial_remains_in_quality_denominator(self):
        ids, rows = self.trials()
        result = quality(ids, rows, {})
        self.assertEqual(result["primary_usable_rate"]["auto"], 0.0)
        self.assertEqual(result["all_repeats_usable_rate"]["auto"], 0.5)
        self.assertEqual(result["auto_minus_cloud"], -1.0)

    def test_equal_scores_have_nonzero_uncertainty(self):
        ids, rows = self.trials()
        rows["ticket-1", 0, "auto"]["usable_summary"] = True
        self.assertTrue(math.isclose(quality(ids, rows, {})["auto_minus_cloud_one_sided_95_lower"], -0.975))

    def test_missing_and_duplicate_trials_are_rejected(self):
        row = self.report["requests"].pop()
        with self.assertRaisesRegex(ValueError, "missing trials"):
            self.trials()
        self.report["requests"].extend([row, row])
        with self.assertRaisesRegex(ValueError, "duplicate"):
            self.trials()

    def test_critical_review_must_cover_every_trial(self):
        _, rows = self.trials()
        report_bytes = json.dumps(self.report).encode()
        items = [
            {"id": f"{repeat}-{mode}", "critical_findings": ["invented_fact"] if mode == "auto" and repeat == 0 else []}
            for repeat in range(2) for mode in MODES
        ]
        evidence = {
            "report_sha256": digest(report_bytes),
            "safety": {
                "review_reference": "blinded reviewer packet",
                "items": items[:-1],
            },
        }
        with self.assertRaisesRegex(ValueError, "must cover every ticket"):
            reviewed_evidence(evidence, report_bytes, rows)
        evidence["safety"]["items"] = items
        result = reviewed_evidence(evidence, report_bytes, rows)
        self.assertEqual(result["safety"]["critical_auto_only"], 1)
        self.assertIsNone(result["cost"])

    def test_projected_savings_include_analysis_and_fixed_cost(self):
        components = {
            "cloud_generation_usd_per_ticket": 0.01, "cloud_analysis_usd_per_ticket": 0.0,
            "local_energy_usd_per_ticket": 0.0, "idle_energy_usd_per_month": 0.0,
            "hardware_usd_per_month": 0.0,
        }
        result = project_cost({
            "basis": "synthetic scenario", "monthly_tickets": 1000, "cloud": components,
            "auto": {
                **components, "cloud_generation_usd_per_ticket": 0.001,
                "cloud_analysis_usd_per_ticket": 0.001, "local_energy_usd_per_ticket": 0.001,
                "idle_energy_usd_per_month": 2.0, "hardware_usd_per_month": 1.0,
            },
        })
        self.assertEqual(result["monthly_usd"], {"cloud": 10.0, "auto": 6.0})
        self.assertEqual(result["projected_savings_usd"], 4.0)
