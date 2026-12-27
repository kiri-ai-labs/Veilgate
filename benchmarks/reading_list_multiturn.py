#!/usr/bin/env python3
"""Build and incrementally revise a reading-list page through Veilgate Auto."""

import argparse
from decimal import Decimal
import json
from pathlib import Path
import re
import sys
from urllib.error import URLError

from compare import add_costs, http, request_case
from single_question import cost

BOOKS = (
    ("small-hours", "Small Hours", "Mira Chen", "Reading", "Read a chapter before breakfast."),
    ("river-notes", "River Notes", "Theo Lin", "Up next", "Bring this on the next train ride."),
    ("room-for-rain", "A Room for Rain", "Nora Wu", "Finished", "Revisit the closing essay."),
)
BOOK_LIST = "\n".join(
    f'- <article data-book="{key}"> with h2 `{title}`, author `{author}`, and status `{status}`.'
    for key, title, author, status, _ in BOOKS
)
BASE = f"""Create Quiet Shelf, an offline, English, single-file reading-list page.
Return only the complete HTML document in one html code fence, with inline CSS.
Use no scripts, event handlers, external URLs, imports, images, or other assets.
Include lang="en", the viewport meta tag, a main landmark, and one h1 "Quiet Shelf".
Use these three books in this exact displayed order:
{BOOK_LIST}
Set the reading list in three side-by-side columns at 1200 px.
Give it the feel of a library checkout card: deep blue ink, cool paper,
muted plum for status, and a deliberate type hierarchy. Use system fonts.
Keep the page compact. No extra navigation, example text, or placeholder controls."""
ROUNDS = (
    ("Build the reading list", BASE),
    ("Adapt the existing layout", """Revise your last HTML, keeping all three books,
their titles, authors, statuses, and order. Keep the three columns at 1200 px.
Change the same list to two columns at 800 px and one column at 375 px.
The page must not scroll horizontally at those widths. Keep it a single HTML
document with inline CSS, no scripts, and no external resources. Return the full
updated HTML document in one html code fence."""),
    ("Add expandable notes", """Extend that responsive reading list. Keep the books,
metadata, and grid behavior. Add exactly one native <details> per book, closed
by default, with a visible <summary>Reading note</summary> and its own note:
""" + "\n".join(f"- {title}: {note}" for _, title, _, _, note in BOOKS)
     + """
Tabs should reach each summary, and Enter should open and close it.
Keep the page fully offline with no scripts. Return the full updated HTML
document in one html code fence."""),
)

MARKDOWN_FENCE = re.compile(r"^```([a-z0-9_-]*)[ \t]*\r?\n(.*?)^```[ \t]*$", re.I | re.M | re.S)
COMPLETE_HTML = re.compile(r"^<!doctype\s+html\s*>.*</html>\s*$", re.I | re.S)
POLICY = (
    "default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; "
    "form-action 'none'; frame-src 'none'; sandbox allow-same-origin"
)


def page_source(answer):
    candidate = answer.strip()
    matches = [
        body.strip() for language, body in MARKDOWN_FENCE.findall(candidate)
        if language.lower() == "html" or (not language and COMPLETE_HTML.fullmatch(body.strip()))
    ]
    return matches[0] if len(matches) == 1 else candidate


def offline_page(browser, source):
    page = browser.new_page(viewport={"width": 1200, "height": 800}, accept_downloads=False)
    url = "https://reading-list.invalid/"
    page.route("**/*", lambda route: route.fulfill(
        body=source, headers={"content-type": "text/html; charset=utf-8",
                              "content-security-policy": POLICY},
    ) if route.request.url == url else route.abort())
    page.goto(url)
    return page


def grade(browser, answer, stage, screenshot):
    source = page_source(answer)
    checks = {}

    def check(name, result):
        checks[name] = bool(result)

    check("Complete HTML document", COMPLETE_HTML.fullmatch(source))
    page = offline_page(browser, source)
    try:
        check("English semantic page and viewport", page.evaluate("""() => {
          const main = document.querySelectorAll('main');
          const headings = document.querySelectorAll('h1');
          return document.documentElement.lang === 'en' && main.length === 1
            && headings.length === 1 && headings[0].textContent.trim() === 'Quiet Shelf'
            && !!document.querySelector('meta[name="viewport"][content*="width=device-width"]');
        }"""))
        offline_label = "Offline markup with no external assets" if stage >= 4 else "Offline markup without scripts or external assets"
        check(offline_label, page.evaluate("""allowScripts => {
          const banned = 'iframe,object,embed,base,link,form,meta[http-equiv],'
            + (allowScripts ? 'script[src]' : 'script');
          return !document.querySelector(banned) &&
            [...document.querySelectorAll('*')].every(e =>
              [...e.attributes].every(a => !/^on/i.test(a.name)
                && (!/^(href|src|srcset|action|poster|data|xlink:href)$/i.test(a.name)
                    || a.value.startsWith('#')))) &&
            [...document.querySelectorAll('style,[style]')].every(e =>
              !/(?:(?:url)\\s*\\(|@import)/i.test(e.getAttribute('style') || e.textContent));
        }""", stage >= 4))
        check("Inline design styles", page.locator("style").count() > 0)

        cards = page.locator("main article[data-book]")
        keys = cards.evaluate_all("(cards) => cards.map(card => card.dataset.book)")
        check("Three books in original order", keys == [book[0] for book in BOOKS])
        for key, title, author, status, _ in BOOKS:
            card = page.locator(f'article[data-book="{key}"]')
            check(f"{title}: title, author and status", card.count() == 1 and card.evaluate(
                "(el, [title, author, status]) => {"
                "const h = el.querySelector('h2'); return h?.textContent.trim() === title"
                " && el.innerText.toLowerCase().includes(author.toLowerCase())"
                " && el.innerText.toLowerCase().includes(status.toLowerCase()); }",
                [title, author, status],
            ))

        widths = [(1200, [3])] if stage == 1 else [(1200, [3]), (800, [2, 1]), (375, [1, 1, 1])]
        for width, expected in widths:
            page.set_viewport_size({"width": width, "height": 800})
            positions = cards.evaluate_all("""cards => cards.map(card => {
              const r = card.getBoundingClientRect();
              return {x: r.x, y: r.y, w: r.width, h: r.height};
            })""")
            rows = {}
            for position in positions:
                if position["w"] <= 0 or position["h"] <= 0:
                    continue
                y = round(position["y"])
                rows.setdefault(y, []).append(position["x"])
            check(f"Column layout at {width}px", [len(xs) for xs in rows.values()] == expected
                  and all(xs == sorted(set(xs)) for xs in rows.values()))
            if stage >= 2:
                check(f"No horizontal overflow at {width}px", page.evaluate(
                    "() => document.documentElement.scrollWidth <= window.innerWidth",
                ))

        if stage >= 3:
            for key, title, _, _, note in BOOKS:
                details = page.locator(f'article[data-book="{key}"] details')
                summary = details.locator("summary")
                check(f"{title}: closed native note", details.count() == 1 and summary.count() == 1
                      and summary.is_visible() and summary.inner_text().strip() == "Reading note"
                      and details.evaluate("(e, note) => !e.open && e.textContent.includes(note)", note))
            summaries = page.locator("main article[data-book] details summary")
            keyboard_ok = summaries.count() == len(BOOKS)
            if keyboard_ok:
                for summary in summaries.all():
                    # Later revisions insert a filter and favorite buttons into the tab order.
                    for _ in range(12):
                        page.keyboard.press("Tab")
                        if summary.evaluate("(el) => document.activeElement === el"):
                            break
                    summary.press("Enter")
                    opened = summary.evaluate("(el) => document.activeElement === el && el.parentElement.open")
                    summary.press("Enter")
                    closed = summary.evaluate("(el) => !el.parentElement.open")
                    keyboard_ok &= opened and closed
            check("Keyboard toggles all notes", keyboard_ok)

        if stage >= 4:
            from reading_list_interactive import grade_interactive
            checks.update(grade_interactive(browser, source, stage))

        if screenshot is not None and all(checks.values()):
            for width in ([1200] if stage == 1 else [1200, 375]):
                page.set_viewport_size({"width": width, "height": 800})
                page.screenshot(path=screenshot.with_name(f"{screenshot.stem}-{width}.png"), full_page=True)
    finally:
        page.context.close()
    return source, checks


def persist(path, data):
    tmp = path.with_suffix(".tmp")
    tmp.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    tmp.replace(path)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--url", default="http://127.0.0.1:7126")
    parser.add_argument("--output", type=Path, required=True, help="New directory for scores and versions")
    parser.add_argument("--resume", action="store_true", help="Continue after the last accepted round")
    parser.add_argument("--model", help="Use only this configured cloud model")
    parser.add_argument("--interactive", action="store_true", help="Run five stages, including filtering and saved favorites")
    parser.add_argument("--cost-only", action="store_true", help="Save only the total API cost")
    parser.add_argument("--max-attempts", type=int, default=3, choices=range(1, 6))
    parser.add_argument("--chromium", help="Optional path to a Chromium executable")
    args = parser.parse_args()
    if args.resume and (args.model or args.cost_only):
        parser.error("--resume is only supported for full Auto reports")
    rounds = ROUNDS
    benchmark = "quiet-shelf"
    if args.interactive:
        from reading_list_interactive import EXTRA_ROUNDS
        rounds += tuple(EXTRA_ROUNDS)
        benchmark = "quiet-shelf-interactive"
    from playwright.sync_api import sync_playwright

    with http(args.url, "/v1/veilgate/requests?limit=1") as response:
        json.load(response)["data"]
    report = {"benchmark": benchmark, "rounds": [], "status": "running"}
    history = []
    subtotal = Decimal(0)
    complete = True
    if args.resume:
        report = json.loads((args.output / "scores.json").read_text(encoding="utf-8"))
        if report.get("benchmark") != benchmark or not report["rounds"]:
            parser.error("the output directory must contain a Quiet Shelf report with accepted rounds")
        if any("accepted_html" not in round_ for round_ in report["rounds"]):
            parser.error("resuming requires all previously recorded rounds to have an accepted version")
        last = report["rounds"][-1]
        source = (args.output / last["accepted_html"]).read_text(encoding="utf-8")
        history = [
            {"role": "user", "content": last["instruction"]},
            {"role": "assistant", "content": f"```html\n{source}\n```"},
        ]
        subtotal = Decimal(report["known_or_estimated_api_cost_usd"])
        complete = report["total_api_cost_usd"] is not None
        report["status"] = "running"
    else:
        args.output.mkdir(parents=True)

    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(
            executable_path=args.chromium, headless=True, args=["--disable-background-networking"],
        )
        for stage, (title, question) in enumerate(rounds, 1):
            if stage <= len(report["rounds"]):
                continue
            round_report = {"round": stage, "title": title, "instruction": question, "attempts": []}
            report["rounds"].append(round_report)
            replaces = None
            retry_history = []
            for attempt in range(1, args.max_attempts + 1):
                user = {"role": "user", "content": question}
                row = request_case(
                    args.url, "cloud" if args.model else "auto",
                    {"id": f"reading-list-{stage}", "messages": [
                        *history, user, *retry_history,
                    ]}, attempt, kind="question", save_answers=True, replaces=replaces,
                    model=args.model,
                )
                try:
                    add_costs(args.url, [row])
                except (OSError, ValueError, KeyError) as error:
                    row["billing_lookup_error"] = str(error)
                amount, priced = cost(row)
                subtotal += amount if amount is not None else Decimal(0)
                complete &= priced
                row["api_cost_usd"] = str(amount) if amount is not None else None
                row["cost_complete"] = priced
                row["replaces"] = replaces

                answer = row.get("answer")
                if args.model and (row.get("model") != args.model or row.get("provider") != "cloud"):
                    answer = None
                stem = f"round-{stage}-attempt-{attempt}"
                checks = {}
                if answer is not None:
                    screenshot = None if args.cost_only else args.output / f"{stem}.png"
                    source, checks = grade(browser, answer, stage, screenshot)
                    if not args.cost_only:
                        (args.output / f"{stem}.html").write_text(source, encoding="utf-8")
                passed = bool(checks) and all(checks.values())
                row["checks"] = checks
                row["score"] = round(100 * sum(checks.values()) / len(checks), 1) if checks else None
                row["passed"] = passed
                round_report["attempts"].append(row)
                report["known_or_estimated_api_cost_usd"] = str(subtotal)
                report["total_api_cost_usd"] = str(subtotal) if complete else None
                if passed:
                    round_report["accepted_html"] = f"{stem}.html"
                    if not args.cost_only:
                        (args.output / "index.html").write_text(source, encoding="utf-8")
                if args.cost_only:
                    persist(args.output / "cost.json", {
                        "total_api_cost_usd": report["total_api_cost_usd"],
                    })
                else:
                    persist(args.output / "scores.json", report)
                    print(
                        f"Round {stage}.{attempt} {row.get('model', 'unknown')}: "
                        f"{row['score']}/100, API estimate {row['api_cost_usd']}",
                        flush=True,
                    )

                request_id = row.get("request_id")
                if not args.cost_only and request_id and checks and (passed or row["score"] == 0):
                    try:
                        with http(args.url, "/v1/veilgate/feedback", {
                            "request_id": request_id, "rating": 1 if passed else -1,
                        }):
                            row["feedback_saved_to_gateway"] = True
                    except (OSError, URLError) as error:
                        row["feedback_error"] = str(error)
                    persist(args.output / "scores.json", report)
                if passed:
                    # Carry forward the latest accepted document within local context limits.
                    history = [user, {"role": "assistant", "content": f"```html\n{source}\n```"}]
                    break
                if not request_id or answer is None:
                    break
                replaces = None if args.model else request_id
                failures = "; ".join(name for name, ok in checks.items() if not ok)
                retry_history = [
                    {"role": "assistant", "content": answer},
                    {"role": "user", "content": "Revise the full HTML to fix these reviewer checks: "
                     f"{failures}. Preserve requirements that already pass."},
                ]
            if "accepted_html" not in round_report:
                report["status"] = "failed"
                break
        else:
            report["status"] = "passed"
        browser.close()
    if not args.cost_only:
        persist(args.output / "scores.json", report)
    return int(report["status"] != "passed")


if __name__ == "__main__":
    sys.exit(main())
