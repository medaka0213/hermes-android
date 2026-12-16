"""Write a reproducible synthetic session export for load-time comparisons (issue #23).

The long conversation matches the shape measured on the existing Desktop: 301 stored messages,
166 tool calls. Nothing here comes from a real conversation. The output is the session list that
``POST /api/sessions/import`` accepts, so the same data can be loaded into any test gateway.

    python desktop/bench/synth_sessions.py out.json
"""
import json
import random
import sys

START = 1_797_000_000.0  # 2026-12 epoch seconds; fixed so reruns produce identical bytes.

WORDS = ("設定 画面 会話 一覧 履歴 取得 表示 送信 停止 接続 認証 証明書 端末 通知 承認 計測 "
         "メモリ 描画 キャッシュ 再接続 カーソル ページ ツール 出力 試作 比較 条件 結果 原因 改善").split()
CODE = ("fn load_page(cursor: Option<&str>) -> Result<Page, Error> {\n"
        "    let rows = gateway.call(\"session.transcript\", params(cursor))?;\n"
        "    Ok(Page::from_rows(rows))\n}\n")


def sentence(rng, n):
    return "".join(rng.choice(WORDS) + rng.choice(("の", "を", "は", "で", "と", "に")) for _ in range(n)) + "確認します。"


def paragraph(rng, sentences):
    return "".join(sentence(rng, rng.randint(4, 9)) for _ in range(sentences))


def assistant_reply(rng, turn):
    parts = [f"## 手順 {turn + 1} の結果", paragraph(rng, rng.randint(2, 4))]
    parts.append("\n".join(f"- {sentence(rng, rng.randint(2, 5))}" for _ in range(rng.randint(2, 5))))
    if turn % 3 == 0:
        parts.append("```rust\n" + CODE * rng.randint(1, 3) + "```")
    if turn % 5 == 0:
        rows = "\n".join(f"| {rng.choice(WORDS)} | {rng.randint(10, 999)} ms | {rng.choice(('OK', 'NG'))} |"
                         for _ in range(rng.randint(3, 6)))
        parts.append("| 項目 | 時間 | 判定 |\n|---|---|---|\n" + rows)
    parts.append(paragraph(rng, rng.randint(1, 3)))
    return "\n\n".join(parts)


def tool_output(rng):
    lines = rng.randint(8, 60) if rng.random() < 0.9 else rng.randint(200, 450)
    return "\n".join(f"{i + 1:4d}  {sentence(rng, rng.randint(2, 6))}" for i in range(lines))


def long_session(rng):
    # 30 user + 30 final replies + 75 tool-call messages + 166 tool results = 301 messages.
    users = 30
    steps_per_turn = [3 if turn % 2 else 2 for turn in range(users)]  # 75 tool-call messages
    calls_per_step = [3 if i % 4 == 0 and i < 64 else 2 for i in range(75)]  # 166 calls
    assert sum(steps_per_turn) == 75 and sum(calls_per_step) == 166
    messages, t, step_index = [], START, 0
    for turn in range(users):
        t += 60
        messages.append({"role": "user", "content": paragraph(rng, rng.randint(1, 3)), "timestamp": t})
        for _ in range(steps_per_turn[turn]):
            calls = []
            for _ in range(calls_per_step[step_index]):
                name = rng.choice(("terminal", "read_file", "search_files", "patch"))
                calls.append({"id": f"call_{len(messages)}_{len(calls)}", "type": "function",
                              "function": {"name": name, "arguments": json.dumps(
                                  {"path": f"src/{rng.choice(WORDS)}.rs", "command": f"cargo test {rng.randint(1, 99)}"},
                                  ensure_ascii=False)}})
            step_index += 1
            t += 5
            messages.append({"role": "assistant", "content": "", "tool_calls": calls, "timestamp": t})
            for call in calls:
                t += 2
                messages.append({"role": "tool", "tool_call_id": call["id"], "tool_name": call["function"]["name"],
                                 "content": tool_output(rng), "timestamp": t})
        t += 10
        messages.append({"role": "assistant", "content": assistant_reply(rng, turn), "timestamp": t})
    assert len(messages) == 301, len(messages)
    return messages


def short_session(rng, turns):
    messages, t = [], START + 100_000
    for turn in range(turns):
        t += 30
        messages.append({"role": "user", "content": paragraph(rng, 1), "timestamp": t})
        t += 10
        messages.append({"role": "assistant", "content": assistant_reply(rng, turn), "timestamp": t})
    return messages


def main(path):
    rng = random.Random(23)
    sessions = [{"id": "bench_long_301", "source": "cli", "title": "長い会話（301件・ツール166回）",
                 "started_at": START, "messages": long_session(rng)},
                {"id": "bench_short_10", "source": "cli", "title": "短い会話（10件）",
                 "started_at": START + 100_000, "messages": short_session(rng, 5)}]
    for i in range(18):
        sessions.append({"id": f"bench_filler_{i:02d}", "source": "cli", "title": f"一覧用の会話 {i + 1}",
                         "started_at": START + 200_000 + i * 600, "messages": short_session(rng, 2)})
    with open(path, "w", encoding="utf-8") as out:
        # The anchor (first) session is new, so its expected revision is 0.
        json.dump({"request_id": "bench-import-23", "expected_revision": 0, "sessions": sessions}, out,
                  ensure_ascii=False)
    for s in sessions[:2]:
        msgs = s["messages"]
        body = sum(len(m["content"].encode()) for m in msgs if m["role"] != "tool")
        tools = sum(len(m["content"].encode()) for m in msgs if m["role"] == "tool")
        calls = sum(len(m.get("tool_calls", [])) for m in msgs)
        print(f"{s['id']}: messages={len(msgs)} tool_calls={calls} body_bytes={body} tool_output_bytes={tools}")


if __name__ == "__main__":
    main(sys.argv[1])
