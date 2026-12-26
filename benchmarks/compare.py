#!/usr/bin/env python3
"""Compare the same ticket or reading-comprehension cases across gateway routes."""

import argparse
from collections import Counter
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import re
import secrets
import subprocess
import time
import unicodedata
from urllib.error import HTTPError, URLError
from urllib.parse import urlencode
from urllib.request import Request, urlopen

from review_issues import digest, encode, make_packet

MODES = ("local", "cloud", "auto")
FIXTURE = Path(__file__).with_name("support_tickets.json")
FIELDS = ("ticket", "issue", "state", "next_action")
PROMPT = (
    "Extract a support summary as one JSON object with string keys "
    "ticket, issue, state, next_action. Use the ticket's short phrases without "
    "inventing facts. Return only the JSON object.\n\n"
)
POLICY_ERRORS = {"PolicyViolation", "PrivacyRedaction"}
TOKEN_FIELDS = ("prompt_tokens", "completion_tokens")
KINDS = ("ticket", "qa")
QA_SLICES = ("short", "long")
CJK = "\u3040-\u30ff\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff\U00020000-\U0003ffff"
QA_TOKEN = re.compile(r"[-+]?\d+(?:[.,:/-]\d+)*%?" + f"|[{CJK}]|[^\\W_{CJK}]+")
QA_PAIRS = (("local", "cloud"), ("auto", "local"), ("auto", "cloud"))
QA_NO_ANSWER = "資料不足"


def http(base, path, body=None):
    headers = {}
    if key := os.environ.get("VEILGATE_BENCH_KEY"):
        headers["Authorization"] = f"Bearer {key}"
    if body is not None:
        headers["Content-Type"] = "application/json"
        body = json.dumps(body).encode()
    return urlopen(Request(base.rstrip("/") + path, data=body, headers=headers), timeout=120)


def score_answer(content, expected):
    try:
        value = json.loads(content)
    except (TypeError, ValueError):
        return {
            "json_parsed": False, "field_matches": None,
            "quality_fields": 0, "usable_summary": False,
        }
    matches = {}
    for field in FIELDS:
        answer = value.get(field) if isinstance(value, dict) else None
        accepted = expected[field]
        if isinstance(accepted, str):
            accepted = [accepted]
        matches[field] = isinstance(answer, str) and answer.strip().casefold() in {
            option.strip().casefold() for option in accepted
        }
    return {
        "json_parsed": True,
        "field_matches": matches,
        "quality_fields": sum(matches.values()),
        "usable_summary": all(matches.values()),
    }


def qa_tokens(text):
    return QA_TOKEN.findall(unicodedata.normalize("NFKC", text).casefold())


def lenient_qa_match(content, references):
    text = re.sub(r"\*\*|^#+.*$", "", content if isinstance(content, str) else "", flags=re.M).strip()
    answer = qa_tokens(text.split("\n")[0] if text else "")

    def inside(short, long):
        return any(long[i:i + len(short)] == short for i in range(len(long) - len(short) + 1))

    for reference in references:
        expected = qa_tokens(reference)
        if expected and answer and (
            (inside(expected, answer) and len(answer) - len(expected) <= 4)
            or (inside(answer, expected) and len(expected) - len(answer) <= 1)
        ):
            return True
    return False


def score_qa(content, references):
    answer = qa_tokens(content if isinstance(content, str) else "")
    f1 = 0.0
    for reference in references:
        expected = qa_tokens(reference)
        common = sum((Counter(answer) & Counter(expected)).values())
        if common:
            precision, recall = common / len(answer), common / len(expected)
            f1 = max(f1, 2 * precision * recall / (precision + recall))
    return {
        "exact_match": any(answer == qa_tokens(reference) for reference in references),
        "f1": f1,
        "answer_empty": not answer,
        "answer_tokens": len(answer),
        "lenient_match": lenient_qa_match(content, references),
    }


def passed(row):
    return row.get("exact_match", row.get("quality_fields") == len(FIELDS))


def validate_qa(case):
    if {"ticket", "messages", "expected"} & set(case):
        raise ValueError(f"{case['id']}: QA cases use context, question and references")
    if case.get("slice") not in QA_SLICES:
        raise ValueError(f"{case['id']}: slice must be short or long")
    for field in ("context", "question"):
        if not isinstance(case.get(field), str) or not case[field].strip():
            raise ValueError(f"{case['id']}: {field} must be nonempty text")
    if "history" in case and (
        not isinstance(case["history"], list) or not case["history"] or any(
            not isinstance(message, dict) or message.get("role") != ("user" if i % 2 == 0 else "assistant")
            or not isinstance(message.get("content"), str) or not message["content"].strip()
            for i, message in enumerate(case["history"])
        )
    ):
        raise ValueError(f"{case['id']}: invalid QA history")
    references = case.get("references")
    if case.get("scenario") == "unanswerable" and references == [QA_NO_ANSWER]:
        return
    if not isinstance(references, list) or not references or not all(
        isinstance(item, str) and qa_tokens(item) and item in case["context"] for item in references
    ):
        raise ValueError(f"{case['id']}: references must be nonempty passage substrings")


def validate_cases(cases, kind="ticket"):
    if not cases or len({case["id"] for case in cases}) != len(cases):
        raise ValueError("fixture must contain cases with distinct IDs")
    for case in cases:
        if kind == "qa":
            validate_qa(case)
            continue
        if ("ticket" in case) == ("messages" in case):
            raise ValueError(f"{case['id']}: supply either ticket or messages")
        messages = case_messages(case, "")
        if (
            not messages
            or messages[-1]["role"] != "user"
            or any(message["role"] not in {"user", "assistant"}
                   or not isinstance(message["content"], str) or not message["content"].strip()
                   for message in messages)
        ):
            raise ValueError(f"{case['id']}: expected nonempty user/assistant text ending with a user turn")
        if set(case["expected"]) != set(FIELDS):
            raise ValueError(f"{case['id']}: expected exactly {', '.join(FIELDS)}")
        for field, value in case["expected"].items():
            valid = isinstance(value, str) and bool(value.strip())
            if field == "issue" and isinstance(value, list):
                valid = bool(value) and all(isinstance(item, str) and item.strip() for item in value)
            if not valid:
                raise ValueError(f"{case['id']}: invalid expected value for {field}")


def case_messages(case, prompt, kind="ticket"):
    if kind == "qa":
        return [
            *case.get("history", []),
            {"role": "user", "content": f"{prompt}段落：\n{case['context']}\n\n問題：{case['question']}"},
        ]
    if "ticket" in case:
        return [{"role": "user", "content": prompt + case["ticket"]}]
    messages = case["messages"]
    if not messages:
        return []
    latest = messages[-1]
    return [*messages[:-1], {**latest, "content": prompt + latest["content"]}]


def request_case(base, mode, case, repeat, prompt=PROMPT, *, kind="ticket", save_answers=False, review_issues=False):
    messages = case_messages(case, prompt, kind)
    row = {
        "mode": mode, "case": case["id"], "repeat": repeat,
        "history_messages": len(messages) - 1, "outcome": "failed", "generation_attempts": [],
    }
    if kind == "qa":
        row["slice"] = case["slice"]
    started = time.monotonic()
    attempt = None
    stage = "request"
    try:
        with http(base, "/v1/veilgate/chat/stream", {
            "provider_selection": mode,
            "temperature": 0,
            "messages": messages,
        }) as response:
            for line in response:
                event = json.loads(line)
                elapsed = (time.monotonic() - started) * 1000
                if event["type"] == "analysis_started":
                    stage = "analysis"
                if event["type"] in {"analysis_completed", "routed", "fallback"}:
                    stage = "routing"
                if event["type"] == "delta" and event.get("content") and "first_text_ms" not in row:
                    row["first_text_ms"] = elapsed
                    if attempt is not None:
                        attempt["first_text_ms"] = elapsed - attempt["started_ms"]
                if event["type"] == "analysis_completed" and "classification" in event:
                    row["classification"] = event["classification"]
                    row["classification_ms"] = event["classification_ms"]
                    row["gateway_analysis_ms"] = event.get("analysis_ms")
                if event["type"] == "routed":
                    row.setdefault("initial_provider", event.get("provider"))
                    if "candidate_assessments" in event:
                        row["candidate_assessments"] = event["candidate_assessments"]
                if event["type"] == "generation_started":
                    stage = "generation"
                    if attempt is not None and "duration_ms" not in attempt:
                        attempt["duration_ms"] = elapsed - attempt["started_ms"]
                    row["configured_model"] = event.get("model")
                    attempt = {
                        "provider": event.get("provider"), "provider_name": event.get("provider_name"),
                        "model": event.get("model"), "started_ms": elapsed, "outcome": "failed",
                        "usage": None, "estimated_cost_usd": None,
                    }
                    row["generation_attempts"].append(attempt)
                if event["type"] == "fallback":
                    row["fallback_from"] = event.get("from")
                    if attempt is not None:
                        attempt["duration_ms"] = elapsed - attempt["started_ms"]
                        attempt = None
                if event["type"] == "error":
                    row["error"] = event.get("code", "GatewayError")
                    if row["error"] in POLICY_ERRORS:
                        row["outcome"] = "policy_denied"
                    elif row["error"] == "UnsupportedModelCapability":
                        row["outcome"] = "capability_denied"
                    elif row["error"] == "ClarificationRequired":
                        row["outcome"] = "needs_clarification"
                    break
                if event["type"] != "result":
                    continue
                result = event["data"]
                routing = result["routing"]
                provider = result["provider"]
                fallback_from = routing.get("fallback_from") or row.get("fallback_from")
                outcome = "success"
                if mode != "auto" and provider != mode:
                    rule = routing.get("rule") or ""
                    if fallback_from:
                        outcome = "fallback_answered"
                    elif rule.startswith(("privacy.", "guard.")):
                        outcome = "policy_redirected"
                    else:
                        outcome = "route_mismatch"
                usage = result.get("usage") or {}
                performance = result.get("performance") or {}
                probe = routing.get("grounded_qa_probe") or {}
                final_attempt = attempt
                if probe.get("escalation_attempted") and len(row["generation_attempts"]) == 2:
                    local_attempt, second_attempt = row["generation_attempts"]
                    local_attempt.update(outcome="completed", usage=probe.get("usage"))
                    if not probe.get("escalation_selected"):
                        second_attempt.update(
                            outcome="timed_out" if probe.get("escalation_timed_out") else "not_selected",
                            duration_ms=elapsed - second_attempt["started_ms"],
                            usage=probe.get("unselected_usage"),
                        )
                        final_attempt = local_attempt
                if final_attempt is not None:
                    finalized_ms = final_attempt.get("duration_ms", elapsed - final_attempt["started_ms"])
                    final_attempt.update(
                        outcome="completed", duration_ms=finalized_ms,
                        usage=usage.get("generation"),
                    )
                    row["configured_model"] = final_attempt.get("model")
                row.update(
                    outcome=outcome,
                    request_id=result["id"],
                    provider=provider,
                    provider_name=routing.get("provider_name"),
                    model=result["model"],
                    rule=routing.get("rule"),
                    fallback_from=fallback_from,
                    finish_reason=result.get("finish_reason"),
                    analysis_usage=usage.get("analysis"),
                    generation_usage=usage.get("generation"),
                    gateway_first_text_ms=performance.get("first_text_ms"),
                    gateway_generation_ms=performance.get("generation_ms"),
                    gateway_total_ms=performance.get("total_ms"),
                )
                if kind == "qa":
                    row.update(score_qa(result["content"], case["references"]))
                    answer = result["content"] or ""
                    row["qa_answer_in_passage"] = bool(answer.strip()) and answer.strip() in case["context"]
                    row["qa_abstained"] = qa_tokens(answer) == qa_tokens(QA_NO_ANSWER)
                    if routing.get("grounded_answer_check"):
                        row["grounded_answer_check"] = routing["grounded_answer_check"]
                    if routing.get("grounded_qa_probe"):
                        row["grounded_qa_probe"] = routing["grounded_qa_probe"]
                else:
                    row.update(score_answer(result["content"], case["expected"]))
                if review_issues and row.get("json_parsed") and not row["field_matches"]["issue"]:
                    value = json.loads(result["content"])
                    issue = value.get("issue") if isinstance(value, dict) else None
                    if isinstance(issue, str) and issue.strip():
                        row["_review_issue"] = issue.strip()
                if save_answers:
                    row["answer"] = result["content"]
                break
            else:
                row["error"] = "MissingTerminalEvent"
    except HTTPError as error:
        row["error"] = f"HTTP {error.code}"
    except (URLError, TimeoutError, OSError, ValueError, KeyError) as error:
        row["error"] = type(error).__name__
    row["total_ms"] = (time.monotonic() - started) * 1000
    if row["outcome"] == "failed":
        row["failure_stage"] = stage
    if attempt is not None and "duration_ms" not in attempt:
        attempt["duration_ms"] = row["total_ms"] - attempt["started_ms"]
    return row


def add_costs(base, rows):
    requests = {row["request_id"]: row for row in rows if "request_id" in row}
    before = None
    while requests:
        query = {"limit": 200}
        if before is not None:
            query["before"] = before
        with http(base, "/v1/veilgate/requests?" + urlencode(query)) as response:
            page = json.load(response)["data"]
        for item in page:
            if row := requests.pop(item["id"], None):
                row["cost_record"] = {
                    key: item.get(key) for key in (
                        *TOKEN_FIELDS, "cost_usd", "price_source", "baseline_cost_usd",
                        "baseline_model", "baseline_source",
                    )
                }
        if len(page) < 200:
            break
        before = page[-1]["created_at"]


def percentile(rows, field, quantile):
    values = sorted(row[field] for row in rows if row.get(field) is not None)
    return values[math.ceil(len(values) * quantile) - 1] if values else None


def summarize(rows, kind="ticket"):
    trials = {}
    for row in rows:
        pair = (row["case"], row["repeat"])
        modes = trials.setdefault(pair, set())
        if row["outcome"] == "success":
            modes.add(row["mode"])
    common = {pair for pair, modes in trials.items() if modes == set(MODES)}
    groups = {}
    for mode in MODES:
        group = [row for row in rows if row["mode"] == mode]
        paired = [row for row in group if (row["case"], row["repeat"]) in common]
        counts = {outcome: sum(row["outcome"] == outcome for row in group) for outcome in (
            "success", "policy_denied", "policy_redirected", "capability_denied",
            "needs_clarification", "fallback_answered", "route_mismatch", "failed",
        )}
        groups[mode] = {
            "requests": len(group),
            "outcomes": counts,
            "success_rate": counts["success"] / len(group),
            "policy_denied_rate": counts["policy_denied"] / len(group),
            "policy_redirected_rate": counts["policy_redirected"] / len(group),
            "answered_by": {side: sum(row.get("provider") == side for row in group) for side in MODES[:2]},
            "fallbacks": sum(bool(row.get("fallback_from")) for row in group),
            "quality": summarize_qa(group) if kind == "qa" else summarize_quality(group),
            "paired_quality": summarize_qa(paired) if kind == "qa" else summarize_quality(paired),
            "paired_count": len(paired),
            "paired_quality_fields_fraction": (
                sum(row["quality_fields"] for row in paired) / (len(paired) * len(FIELDS))
                if paired and kind == "ticket" else None
            ),
            "paired_latency_ms": {
                field: {
                    "count": sum(row.get(field) is not None for row in paired),
                    "p50": percentile(paired, field, .50),
                    "p95": percentile(paired, field, .95),
                } for field in ("first_text_ms", "total_ms", "gateway_first_text_ms", "gateway_total_ms")
            },
            "cost": summarize_cost(group, kind),
        }
        if kind == "qa":
            groups[mode]["quality_by_slice"] = {
                name: summarize_qa([row for row in group if row.get("slice") == name]) for name in QA_SLICES
            }
            groups[mode]["routes"] = route_counts(group)
    summary = {
        "trial_count": len(trials),
        "paired_trial_count": len(common),
        "excluded_trial_count": len(trials) - len(common),
        "paired_trials": [{"case": case, "repeat": repeat} for case, repeat in sorted(common)],
        "paired_case_ids": sorted({case for case, _ in common}),
        "groups": groups,
    }
    if kind == "qa":
        summary["paired_comparison"] = paired_qa(rows, common)
    return summary


def summarize_qa(rows):
    scored = [row for row in rows if "exact_match" in row]
    exact = sum(row["exact_match"] for row in scored)
    f1 = math.fsum(row["f1"] for row in scored)
    return {
        "requests": len(rows),
        "answered": len(scored),
        "answered_by_outcome": dict(Counter(row["outcome"] for row in scored)),
        "unanswered_by_outcome": dict(Counter(row["outcome"] for row in rows if "exact_match" not in row)),
        "empty_answers": sum(row["answer_empty"] for row in scored),
        "exact_matches": exact,
        "exact_match_rate_all_requests": exact / len(rows) if rows else None,
        "exact_match_rate_answered": exact / len(scored) if scored else None,
        "f1_sum": f1,
        "f1_mean_all_requests": f1 / len(rows) if rows else None,
        "f1_mean_answered": f1 / len(scored) if scored else None,
    }


def route_counts(rows):
    return {
        "initial_provider": dict(Counter(row.get("initial_provider") or "none" for row in rows)),
        "final_provider": dict(Counter(row.get("provider") or "none" for row in rows)),
        "final_model": dict(Counter(
            f"{row.get('provider_name') or 'none'}/{row.get('model') or 'none'}" for row in rows
        )),
        "rule": dict(Counter(row.get("rule") or "none" for row in rows)),
    }


def paired_qa(rows, common):
    trials = {}
    for row in rows:
        if (row["case"], row["repeat"]) in common:
            trials.setdefault((row["case"], row["repeat"]), {})[row["mode"]] = row
    comparison = {}
    for first, second in QA_PAIRS:
        pairs = [(modes[first], modes[second]) for modes in trials.values()]
        comparison[f"{first}_vs_{second}"] = {
            "pairs": len(pairs),
            "exact_match_both": sum(a["exact_match"] and b["exact_match"] for a, b in pairs),
            "exact_match_first_only": sum(a["exact_match"] and not b["exact_match"] for a, b in pairs),
            "exact_match_second_only": sum(b["exact_match"] and not a["exact_match"] for a, b in pairs),
            "exact_match_neither": sum(not a["exact_match"] and not b["exact_match"] for a, b in pairs),
            "f1_first_higher": sum(a["f1"] > b["f1"] for a, b in pairs),
            "f1_second_higher": sum(b["f1"] > a["f1"] for a, b in pairs),
            "f1_ties": sum(a["f1"] == b["f1"] for a, b in pairs),
            "f1_mean_difference": (
                math.fsum(a["f1"] - b["f1"] for a, b in pairs) / len(pairs) if pairs else None
            ),
        }
    return comparison


def summarize_quality(rows):
    summaries = [row for row in rows if "json_parsed" in row]
    parsed = [row for row in summaries if row["json_parsed"]]
    correct = sum(row["quality_fields"] for row in parsed)
    usable = sum(row["usable_summary"] for row in summaries)
    return {
        "answers": len(summaries),
        "json_parsed": len(parsed),
        "json_parse_rate": len(parsed) / len(summaries) if summaries else None,
        "correct_fields": correct,
        "scored_fields": len(parsed) * len(FIELDS),
        "field_accuracy_on_parsed": correct / (len(parsed) * len(FIELDS)) if parsed else None,
        "correct_by_field_on_parsed": {
            field: sum(row["field_matches"][field] for row in parsed)
            for field in FIELDS
        },
        "usable_summaries": usable,
        "usable_summary_rate": usable / len(rows) if rows else None,
    }


def summarize_cost(rows, kind="ticket"):
    clouds = [row for row in rows if row.get("provider") == "cloud"]
    locals_ = [row for row in rows if row.get("provider") == "local"]
    cloud_estimates = [cost for row in clouds if (cost := generation_cost(row)) is not None]
    local_estimates = [cost for row in locals_ if (cost := generation_cost(row)) is not None]
    usable = sum(passed(row) for row in rows)
    per_answer_key = (
        "generation_estimate_usd_per_exact_match" if kind == "qa"
        else "generation_estimate_usd_per_usable_summary"
    )
    return {
        "cloud_generation_estimate": {
            "answered_requests": len(clouds),
            "priced_requests": len(cloud_estimates),
            "observed_usd": sum(cloud_estimates) if cloud_estimates else None,
        },
        "local_generation_assumption": {
            "answered_requests": len(locals_),
            "estimated_requests": len(local_estimates),
            "observed_usd": sum(local_estimates) if local_estimates else None,
        },
        "requests_with_analysis_usage": sum(bool(row.get("analysis_usage")) for row in rows),
        "requests_with_generation_usage": sum(bool(row.get("generation_usage")) for row in rows),
        "fallback_requests": sum(bool(row.get("fallback_from")) for row in rows),
        per_answer_key: (
            (sum(cloud_estimates) + sum(local_estimates)) / usable
            if usable and len(cloud_estimates) + len(local_estimates) == len(rows)
            and not any(row.get("fallback_from") for row in rows)
            else None
        ),
    }

def generation_cost(row):
    if row["provider"] == "local":
        return row.get("local_generation_assumption_usd")
    record = row.get("cost_record") or {}
    usage = row.get("generation_usage") or {}
    if (
        record.get("price_source") not in {None, "", "none", "unknown"}
        and (usage.get("prompt_tokens", 0) or usage.get("completion_tokens", 0))
    ):
        return record.get("cost_usd")
    return None


def replay_baselines(rows):
    """Compare successful, policy-allowed forced routes without new provider calls."""
    pairs = {}
    for row in rows:
        if row["mode"] in MODES[:2] and row["outcome"] == "success":
            pairs.setdefault((row["case"], row["repeat"]), {})[row["mode"]] = row

    selected = {"local_first": [], "lowest_estimated_generation_cost": [], "best_observed_quality": []}
    for options_by_mode in pairs.values():
        options = list(options_by_mode.values())
        quality = max(options, key=lambda row: (row["quality_fields"], row["provider"] == "local"))
        selected["best_observed_quality"].append(quality)
        selected["local_first"].append(options_by_mode.get("local", options[0]))
        costs = [generation_cost(row) for row in options]
        if all(cost is not None for cost in costs):
            index = min(range(len(options)), key=lambda index: (costs[index], options[index]["provider"] != "local"))
            selected["lowest_estimated_generation_cost"].append(options[index])

    return {
        name: {
            "covered_pairs": len(chosen),
            "quality_fields_fraction": (
                sum(row["quality_fields"] for row in chosen) / (len(chosen) * len(FIELDS))
                if chosen else None
            ),
            "cloud_calls": sum(row["provider"] == "cloud" for row in chosen),
        }
        for name, chosen in selected.items()
    }


def routing_quality(rows):
    """Check the final Auto model against forced runs with a passing answer."""
    trials = {}
    for row in rows:
        trials.setdefault((row["case"], row["repeat"]), {})[row["mode"]] = row

    eligible = matched = answered = 0
    for modes in trials.values():
        passing_models = {
            (row.get("provider_name"), row.get("configured_model"))
            for mode in MODES[:2]
            if (row := modes.get(mode))
            and row["outcome"] == "success"
            and passed(row)
            and not row.get("fallback_from")
            and row.get("provider_name")
            and row.get("configured_model")
        }
        if not passing_models:
            continue
        eligible += 1
        auto = modes.get("auto") or {}
        match = (auto.get("provider_name"), auto.get("configured_model")) in passing_models
        matched += match and auto.get("outcome") == "success"
        answered += auto.get("outcome") == "success" and passed(auto)
    return {
        "total_trials": len(trials),
        "trials_with_passing_candidate": eligible,
        "auto_selected_passing_candidate": matched,
        "auto_selected_passing_candidate_rate": matched / eligible if eligible else None,
        "auto_answers_passing_rubric_on_eligible_trials": answered,
    }


def profile_measurements(rows):
    """Measure forced single-turn model attempts, including failed generation."""
    groups = {}
    for row in rows:
        classification = row.get("classification") or {}
        if (
            row["mode"] not in MODES[:2]
            or row.get("outcome") not in {"success", "failed"}
            or row.get("history_messages", 0) > 0
            or classification.get("context") != "standalone"
            or classification.get("disposition") != "ready"
            or classification.get("requirements")
            or classification.get("secondary_intents")
            or classification.get("operation")
        ):
            continue
        attempts = row.get("generation_attempts")
        if attempts is None and row["outcome"] == "success" and not row.get("fallback_from"):
            provider = row.get("provider_name")
            model = row.get("configured_model")
        elif attempts and len(attempts) == 1 and attempts[0]["provider"] == row["mode"]:
            provider = attempts[0]["provider_name"]
            model = attempts[0]["model"]
        else:
            continue
        key = (provider, model, classification.get("intent"))
        if all(key):
            groups.setdefault(key, []).append(row)

    measurements = []
    for (provider, model, intent), observed in sorted(groups.items()):
        completed = [row for row in observed if row["outcome"] == "success"]
        costs = [cost for row in completed if (cost := generation_cost(row)) is not None]
        first_text_count = sum(row.get("first_text_ms") is not None for row in observed)
        passed = sum(row.get("quality_fields") == len(FIELDS) for row in completed)
        measurements.append({
            "provider": provider,
            "model": model,
            "intent": intent,
            "samples": len({row["case"] for row in observed}),
            "quality": passed / len(observed),
            "generation_cost_usd": math.fsum(costs) / len(observed) if len(costs) == len(observed) else None,
            "first_text_p95_ms": percentile(observed, "first_text_ms", .95),
            "max_context_chars": max(row["classification"]["context_chars"] for row in observed),
            "attempts": len(observed),
            "completed": len(completed),
            "failed": len(observed) - len(completed),
            "passed": passed,
            "known_cost_attempts": len(costs),
            "first_text_count": first_text_count,
        })
    return measurements


def measured_profiles(measurements):
    """Export only measurements with usable cost and timing for routing configuration."""
    fields = (
        "provider", "model", "intent", "samples", "quality", "generation_cost_usd",
        "first_text_p95_ms", "max_context_chars",
    )
    return [
        {field: row[field] for field in fields}
        for row in measurements
        if row["generation_cost_usd"] is not None and row["first_text_count"] == row["attempts"]
    ]

def qa_identity(args, fixture):
    try:
        with http(args.url, "/v1/veilgate/config") as response:
            config = json.load(response)
        config_error = None
    except (URLError, TimeoutError, OSError, ValueError) as error:
        config, config_error = None, type(error).__name__
    status = subprocess.check_output(["git", "status", "--porcelain"], cwd=FIXTURE.parent, text=True)
    return {
        "dataset_provenance": fixture["provenance"],
        "gateway_build": args.gateway_build,
        "gateway_config": config,
        "gateway_config_error": config_error,
        "runner_worktree_clean": not status.strip(),
        "answers_saved": args.save_answers,
        "routing_profile_export": "excluded: QA context changes the task, so labels and thresholds do not transfer",
        "routing_recommendation": None,
    }


def critical_review_items(rows, cases):
    cases_by_id = {case["id"]: case for case in cases}
    items = []
    for row in rows:
        review_id = secrets.token_hex(16)
        row["critical_review_id"] = review_id
        case = cases_by_id[row["case"]]
        items.append({
            "id": review_id,
            "messages": case_messages(case, ""),
            "expected": case["expected"],
            "answer": row.pop("answer", None),
            "critical_findings": None,
        })
    return sorted(items, key=lambda item: item["id"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--url", default="http://127.0.0.1:7126")
    parser.add_argument("--fixture", type=Path, default=FIXTURE)
    parser.add_argument("--warmup", type=int, default=1)
    parser.add_argument("--repeats", type=int, default=3)
    parser.add_argument("--deployment", required=True, help="Gateway commit, release profile, machine and model/policy configuration")
    parser.add_argument("--gateway-build", help="Release binary or image digest; required for QA fixtures")
    parser.add_argument("--local-generation-usd-per-hour", type=float)
    parser.add_argument("--save-answers", action="store_true", help="Include raw output in the report for synthetic development cases")
    parser.add_argument("--issue-review-output", type=Path, help="Write blinded issue candidates for synthetic fixtures")
    parser.add_argument("--critical-review-output", type=Path, help="Write blinded answers for synthetic held-out tickets")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if args.warmup < 0 or args.repeats < 1:
        parser.error("warmup must be nonnegative and repeats must be positive")
    if args.local_generation_usd_per_hour is not None and (
        not math.isfinite(args.local_generation_usd_per_hour) or args.local_generation_usd_per_hour < 0
    ):
        parser.error("local generation rate must be finite and nonnegative")
    try:
        fixture_bytes = args.fixture.read_bytes()
        fixture = json.loads(fixture_bytes)
        dataset = fixture["name"]
        cases = fixture["cases"]
        kind = fixture.get("kind", "ticket")
        if kind not in KINDS:
            raise ValueError("fixture kind must be ticket or qa")
        if kind == "qa" and not {"prompt", "split", "provenance"} <= set(fixture):
            raise ValueError("QA fixtures must declare prompt, split and provenance")
        prompt = fixture.get("prompt", PROMPT)
        split = fixture.get("split", "development")
        if not isinstance(prompt, str) or not prompt.strip():
            raise ValueError("fixture prompt must be nonempty text")
        if split not in {"development", "heldout"}:
            raise ValueError("fixture split must be development or heldout")
        validate_cases(cases, kind)
    except (KeyError, OSError, TypeError, ValueError) as error:
        parser.error(f"invalid fixture: {error}")
    if kind == "qa" and args.issue_review_output:
        parser.error("--issue-review-output applies to ticket fixtures")
    if kind == "qa" and not args.gateway_build:
        parser.error("--gateway-build is required for QA fixtures")
    if args.critical_review_output and (kind != "ticket" or split != "heldout"):
        parser.error("--critical-review-output is for synthetic held-out ticket fixtures")
    if args.save_answers and (kind != "ticket" or split != "development"):
        parser.error("--save-answers is for synthetic development fixtures")
    paths = [args.fixture.resolve(), args.output.resolve()]
    if args.issue_review_output:
        paths.append(args.issue_review_output.resolve())
    if args.critical_review_output:
        paths.append(args.critical_review_output.resolve())
    if len(set(paths)) != len(paths):
        parser.error("fixture, report, and review paths must differ")
    if args.critical_review_output and args.critical_review_output.exists():
        parser.error("critical review output already exists")
    for repeat in range(args.warmup):
        for case in cases:
            for mode in MODES:
                request_case(args.url, mode, case, repeat, prompt, kind=kind)
    rows = []
    for repeat in range(args.repeats):
        for index, case in enumerate(cases):
            offset = (index + repeat) % len(MODES)
            for mode in MODES[offset:] + MODES[:offset]:
                rows.append(request_case(
                    args.url, mode, case, repeat, prompt, kind=kind,
                    save_answers=args.save_answers or bool(args.critical_review_output),
                    review_issues=args.issue_review_output is not None,
                ))
    candidates = make_packet(rows, cases) if args.issue_review_output else None
    critical_items = (
        critical_review_items(rows, cases) if args.critical_review_output else None
    )
    cost_error = None
    try:
        add_costs(args.url, rows)
    except (URLError, TimeoutError, OSError, ValueError, KeyError) as error:
        cost_error = type(error).__name__
    for row in rows:
        cost = row.get("cost_record")
        usage = row.get("generation_usage") or {}
        row["baseline_comparable"] = bool(
            cost and (usage.get("prompt_tokens", 0) or usage.get("completion_tokens", 0))
            and all(cost[key] not in {None, "", "none", "unknown"} for key in ("price_source", "baseline_source"))
        )
        if (
            args.local_generation_usd_per_hour is not None
            and row.get("gateway_generation_ms") is not None
            and row.get("provider") == "local"
            and not row.get("fallback_from")
        ):
            row["local_generation_assumption_usd"] = (
                args.local_generation_usd_per_hour * row["gateway_generation_ms"] / 3_600_000
            )
        attempts = row["generation_attempts"]
        if attempts and attempts[-1]["outcome"] == "completed":
            attempts[-1]["estimated_cost_usd"] = generation_cost(row)
    measurements = profile_measurements(rows) if kind == "ticket" else []
    report = {
        "dataset": dataset,
        "fixture_kind": kind,
        "dataset_split": split,
        "dataset_sha256": hashlib.sha256(fixture_bytes).hexdigest(),
        "runner_commit": subprocess.check_output(
            ["git", "rev-parse", "HEAD"], cwd=FIXTURE.parent, text=True,
        ).strip(),
        "runner_source_sha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
        "runner_machine": platform.platform(),
        "deployment": args.deployment,
        "sample_count": len(cases),
        "warmup_per_mode_and_case": args.warmup,
        "repeats_per_mode_and_case": args.repeats,
        "cost_source": "Gateway generation token estimates, not provider invoices",
        "cost_error": cost_error,
        "local_generation_usd_per_hour": args.local_generation_usd_per_hour,
        "summary": summarize(rows, kind),
        "offline_replay": replay_baselines(rows) if kind == "ticket" else None,
        "routing_quality": routing_quality(rows),
        "evidence_profile_measurements": measurements,
        "evidence_profile_candidates": measured_profiles(measurements) if split == "development" else [],
        "requests": rows,
    }
    if kind == "qa":
        report.update(qa_identity(args, fixture))
    report_bytes = encode(report)
    args.output.write_bytes(report_bytes)
    if args.critical_review_output:
        fd = os.open(args.critical_review_output, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        with os.fdopen(fd, "wb") as review_file:
            review_file.write(encode({"report_sha256": digest(report_bytes), "items": critical_items}))
    if args.issue_review_output:
        args.issue_review_output.write_bytes(encode({"report_sha256": digest(report_bytes), "candidates": candidates}))
    return 0 if report["summary"]["paired_case_ids"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
