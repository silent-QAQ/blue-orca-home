"""Loopback model fixture for BrowserSmoke's scheduled browser test."""

import json
from http.server import BaseHTTPRequestHandler, HTTPServer
import sys
from urllib.parse import urlsplit

URL = "https://example.com/"
NOTE = "Example Domain is for use in documentation examples."
steps = 0
site = "example"
entry = {"forum": "https://users.rust-lang.org/latest", "bili": "https://www.bilibili.com/"}


def live_step(messages):
    if steps == 0:
        return tool("list", "browse_page", {"url": entry[site]})
    if steps == 1:
        response = result(messages, "list")
        assert response["ok"], response
        page = response["result"]
        assert not page.get("evidence_text"), "List must not supply author evidence"
        for link in page["links"]:
            url = urlsplit(link["url"])
            if (site == "forum" and url.hostname == "users.rust-lang.org" and url.path.startswith("/t/")
                    or site == "bili" and link.get("kind") == "bili_comment"):
                target = link["url"]
                print(f"DETAIL: {target}", flush=True)
                return tool("detail", "browse_page", {"url": target})
        raise AssertionError(f"No suitable detail link: {page['url']} ({page.get('title', '')}), "
                             f"{len(page['links'])} extracted links")
    if steps == 2:
        response = result(messages, "detail")
        assert response["ok"], response
        page = response["result"]
        if site == "forum":
            assert len(page.get("evidence_text", "")) >= 40 and page["text"] == page["evidence_text"], "No readable forum first post"
            print(f"FIRST POST: {len(page['evidence_text'])} characters", flush=True)
        else:
            assert page.get("detail_kind") == "bili_comment", "Not a video detail page"
            assert page.get("viewer_comments"), f"{page['url']}: {page.get('comment_status', 'No rendered comments')}"
            print(f"COMMENTS: {len(page['viewer_comments'])}", flush=True)
        return {"content": "已读取目标内容"}
    if steps == 3:
        return {"content": "只读测试结束"}
    raise AssertionError("Unexpected model request")


class Model(BaseHTTPRequestHandler):
    def do_POST(self):
        global steps
        try:
            assert self.path == "/v1/chat/completions", self.path
            size = int(self.headers["Content-Length"])
            assert 0 < size <= 1_000_000
            messages = json.loads(self.rfile.read(size))["messages"]
            if site != "example":
                delta = live_step(messages)
            elif steps == 0:
                delta = tool("open", "browse_page", {"url": URL})
            elif steps == 1:
                page = result(messages, "open")
                assert page["ok"] and page["result"]["url"] == URL, page
                assert "documentation examples" in page["result"]["text"], page
                delta = tool("note", "save_study_note", {"sources": URL, "body": NOTE})
            elif steps == 2:
                assert result(messages, "note")["ok"], "Note was not saved"
                delta = {"content": "笔记已保存"}
            elif steps == 3:
                assert any(
                    isinstance(content := m.get("content"), str)
                    and "[学习笔记，请核对来源]" in content
                    and NOTE in content and URL in content
                    for m in messages
                ), "Follow-up request is missing the note or its source"
                delta = {"content": "已召回网页学习笔记"}
            else:
                raise AssertionError("Unexpected model request")
            steps += 1
        except (AssertionError, KeyError, ValueError, TypeError) as error:
            print(f"FAIL: step {steps}: {error}", flush=True)
            self.send_error(500)
            return
        finish = "tool_calls" if "tool_calls" in delta else "stop"
        frames = [{"choices": [{"delta": delta}]},
                  {"choices": [{"delta": {}, "finish_reason": finish}]}]
        body = "".join(f"data: {json.dumps(frame)}\n\n" for frame in frames)
        payload = (body + "data: [DONE]\n\n").encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)
        if steps == 4:
            print("PASS: read public HTTPS page, saved note, and recalled it with its source"
                  if site == "example" else f"PASS: read rendered {site} list and detail", flush=True)


def tool(call_id, name, arguments):
    return {"tool_calls": [{"index": 0, "id": call_id, "type": "function",
                            "function": {"name": name, "arguments": json.dumps(arguments)}}]}


def result(messages, call_id):
    for message in messages:
        if message.get("role") == "tool" and message.get("tool_call_id") == call_id:
            return json.loads(message["content"])
    raise AssertionError(f"No result for {call_id}")


if __name__ == "__main__":
    if len(sys.argv) > 2:
        site = sys.argv[2]
        if site not in entry:
            sys.exit("Site must be forum or bili")
    with HTTPServer(("127.0.0.1", int(sys.argv[1])), Model) as server:
        server.timeout = 60
        print("READY", flush=True)
        for _ in range(4):
            server.handle_request()
        sys.exit(0 if steps == 4 else 1)
