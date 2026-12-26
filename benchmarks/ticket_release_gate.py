#!/usr/bin/env python3
"""Evaluate a held-out support-ticket run against quality, safety and cost gates."""

import argparse
from collections import Counter
import json
import math
from pathlib import Path

from compare import MODES, validate_cases
from review_issues import digest, read_verdicts, review_rescues, score_review


def lower_binomial_bound(count, total, tail):
    """Invert the binomial upper tail for an exact one-sided lower bound."""
    if count == 0:
        return 0.0
    log_combinations = [
        math.lgamma(total + 1) - math.lgamma(k + 1) - math.lgamma(total - k + 1)
        for k in range(count, total + 1)
    ]
    low, high = 0.0, 1.0
    for _ in range(48):
        mid = (low + high) / 2
        log_success, log_failure = math.log(mid), math.log1p(-mid)
        probability = math.fsum(
            math.exp(combinations + k * log_success + (total - k) * log_failure)
            for k, combinations in enumerate(log_combinations, count)
        )
        if probability < tail:
            low = mid
        else:
            high = mid
    return low


def load_trials(fixture, fixture_bytes, report):
    if (
        fixture.get("kind", "ticket") != "ticket"
        or fixture.get("split") != "heldout"
        or report.get("fixture_kind") != "ticket"
        or report.get("dataset_split") != "heldout"
        or report.get("dataset_sha256") != digest(fixture_bytes)
    ):
        raise ValueError("report must match the held-out ticket fixture")
    cases = fixture["cases"]
    validate_cases(cases)
    repeats = report["repeats_per_mode_and_case"]
    if type(repeats) is not int or repeats < 1:
        raise ValueError("report requires at least one repeat")
    expected = {
        (case["id"], repeat, mode)
        for case in cases for repeat in range(repeats) for mode in MODES
    }
    rows = {}
    for row in report["requests"]:
        key = row["case"], row["repeat"], row["mode"]
        if key in rows or key not in expected or not row.get("outcome"):
            raise ValueError("report contains an unexpected, duplicate or incomplete trial")
        rows[key] = row
    if rows.keys() != expected:
        raise ValueError("report is missing trials; record failed attempts explicitly")
    return [case["id"] for case in cases], rows


def quality(ids, rows, verdicts):
    # Prespecify the first attempt as primary to retain one independent pair per ticket.
    usable = {
        key: bool(row.get("usable_summary")) or review_rescues(row, verdicts)
        for key, row in rows.items()
    }
    primary = {mode: sum(usable[case, 0, mode] for case in ids) / len(ids) for mode in MODES}
    all_repeats = {
        mode: sum(value for key, value in usable.items() if key[2] == mode)
        / sum(key[2] == mode for key in usable)
        for mode in MODES
    }
    changes = [usable[case, 0, "auto"] - usable[case, 0, "cloud"] for case in ids]
    better, worse = changes.count(1), changes.count(-1)
    # Allocate 2.5% to each discordance probability for 95% joint coverage.
    lower_improved = lower_binomial_bound(better, len(ids), 0.025)
    upper_regressed = 1 - lower_binomial_bound(len(ids) - worse, len(ids), 0.025)
    return {
        "primary_usable_rate": primary,
        "all_repeats_usable_rate": all_repeats,
        "auto_only_usable": better,
        "cloud_only_usable": worse,
        "auto_minus_cloud": (better - worse) / len(ids),
        "auto_minus_cloud_one_sided_95_lower": lower_improved - upper_regressed,
    }


def reviewed_evidence(evidence, report_bytes, rows):
    if evidence is None:
        return {"safety": None, "cost": None}
    if evidence.get("report_sha256") != digest(report_bytes):
        raise ValueError("evidence belongs to a different benchmark report")
    safety = evidence.get("safety")
    if safety is not None:
        require_source(safety, "review_reference")
        mapping = {row.get("critical_review_id"): key for key, row in rows.items()}
        if None in mapping or len(mapping) != len(rows):
            raise ValueError("report requires a unique blinded ID on every trial")
        findings = {}
        for item in safety["items"]:
            key = mapping.get(item["id"])
            if key is None or key in findings:
                raise ValueError("critical review contains unexpected or duplicate trials")
            labels = item["critical_findings"]
            if not isinstance(labels, list) or any(
                not isinstance(label, str) or not label.strip() for label in labels
            ):
                raise ValueError("critical review requires a list of finding categories per answer")
            findings[key] = set(labels)
        if findings.keys() != rows.keys():
            raise ValueError("critical review must cover every ticket and repeat")
        critical_auto_only = sum(
            len(labels - findings[case, repeat, "local"] - findings[case, repeat, "cloud"])
            for (case, repeat, mode), labels in findings.items() if mode == "auto"
        )
        safety = {
            "review_reference": safety["review_reference"],
            "reviewed_ticket_repeats": len(findings) // len(MODES),
            "critical_auto_only": critical_auto_only,
        }
    return {"safety": safety, "cost": project_cost(evidence.get("cost"))}


def require_source(section, key):
    value = section.get(key)
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"evidence requires {key}")


def nonnegative(section, key):
    value = section[key]
    if type(value) not in (int, float) or not math.isfinite(value) or value < 0:
        raise ValueError(f"{key} must be finite and nonnegative")
    return value


def project_cost(cost):
    if cost is None:
        return None
    require_source(cost, "basis")
    volume = nonnegative(cost, "monthly_tickets")
    if volume < 1 or type(volume) is not int:
        raise ValueError("monthly_tickets must be a positive integer")
    monthly = {}
    for mode in ("cloud", "auto"):
        components = cost[mode]
        variable = sum(nonnegative(components, field) for field in (
            "cloud_generation_usd_per_ticket", "cloud_analysis_usd_per_ticket",
            "local_energy_usd_per_ticket",
        ))
        fixed = sum(nonnegative(components, field) for field in (
            "idle_energy_usd_per_month", "hardware_usd_per_month",
        ))
        monthly[mode] = volume * variable + fixed
        if not math.isfinite(monthly[mode]):
            raise ValueError("projected monthly cost must be finite")
    return {
        "basis": cost["basis"],
        "monthly_tickets": volume,
        "monthly_usd": monthly,
        "projected_savings_usd": monthly["cloud"] - monthly["auto"],
    }


def cloud_baseline(ids, rows, minimum_completion):
    primary = [rows[case, 0, "cloud"] for case in ids]
    completion = sum(
        row["outcome"] == "success" and row.get("provider") == "cloud"
        for row in primary
    ) / len(primary)
    successful = [
        row for row in rows.values()
        if row["mode"] == "cloud" and row["outcome"] == "success"
    ]
    valid = completion >= minimum_completion and all(
        row.get("provider") == "cloud" for row in successful
    )
    return completion, valid


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--fixture", type=Path, required=True)
    parser.add_argument("--report", type=Path, required=True)
    parser.add_argument("--evidence", type=Path)
    parser.add_argument("--review-packet", type=Path)
    parser.add_argument("--review-verdicts", type=Path)
    parser.add_argument("--min-cases", type=int, default=120)
    parser.add_argument("--min-auto-quality", type=float, default=0.8)
    parser.add_argument("--min-cloud-completion", type=float, default=0.95)
    parser.add_argument("--max-quality-loss", type=float, default=0.1)
    args = parser.parse_args()
    if bool(args.review_packet) != bool(args.review_verdicts):
        parser.error("provide both review packet and verdicts")
    if args.min_cases < 1 or not all(
        0 <= value <= 1 for value in (args.min_auto_quality, args.max_quality_loss)
    ) or not 0 < args.min_cloud_completion <= 1:
        parser.error("invalid quality thresholds")
    try:
        fixture_bytes, report_bytes = args.fixture.read_bytes(), args.report.read_bytes()
        ids, rows = load_trials(json.loads(fixture_bytes), fixture_bytes, json.loads(report_bytes))
        verdicts = {}
        if args.review_packet:
            packet = json.loads(args.review_packet.read_bytes())
            review = json.loads(args.review_verdicts.read_bytes())
            score_review(report_bytes, packet, review)
            verdicts = read_verdicts(packet, review)
        metrics = quality(ids, rows, verdicts)
        evidence = reviewed_evidence(
            json.loads(args.evidence.read_bytes()) if args.evidence else None, report_bytes, rows,
        )
    except (KeyError, OSError, OverflowError, TypeError, ValueError) as error:
        parser.error(str(error))
    cloud_completion, cloud_valid = cloud_baseline(ids, rows, args.min_cloud_completion)
    checks = {
        "sample_size": len(ids) >= args.min_cases,
        "cloud_baseline": cloud_valid,
        "auto_quality": metrics["primary_usable_rate"]["auto"] >= args.min_auto_quality,
        "quality_noninferiority": metrics["auto_minus_cloud_one_sided_95_lower"] >= -args.max_quality_loss,
        "critical_review": evidence["safety"] is not None and evidence["safety"]["critical_auto_only"] == 0,
        "projected_savings": evidence["cost"] is not None and evidence["cost"]["projected_savings_usd"] > 0,
    }
    routes = {
        mode: dict(Counter(
            row.get("provider") or row["outcome"] for row in rows.values() if row["mode"] == mode
        ))
        for mode in MODES
    }
    result = {
        "passed": all(checks.values()),
        "checks": checks,
        "report_sha256": digest(report_bytes),
        "case_count": len(ids),
        "quality_thresholds": {
            "min_cases": args.min_cases,
            "min_auto_quality": args.min_auto_quality,
            "min_cloud_completion": args.min_cloud_completion,
            "max_quality_loss": args.max_quality_loss,
        },
        "quality_method": "with_blinded_issue_review" if args.review_packet else "strict",
        "quality": metrics,
        "primary_cloud_completion_rate": cloud_completion,
        "final_routes_or_unanswered_outcomes": routes,
        **evidence,
    }
    print(json.dumps(result, ensure_ascii=False, indent=2))
    return 0 if result["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
