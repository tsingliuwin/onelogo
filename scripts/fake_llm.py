"""本地假模型服务：按脚本返回 OpenAI 兼容的 SSE 流，用于无 API key 时联调 Agent 面板。
用法：python scripts/fake_llm.py [port]
"""
import json, sys
from http.server import BaseHTTPRequestHandler, HTTPServer

PORT = int(sys.argv[1]) if len(sys.argv) > 1 else 18765
STATE = {"n": 0}

def sse(obj):
    return f"data: {json.dumps(obj, ensure_ascii=False)}\n\n".encode("utf-8")

def tool_call_stream(call_id, name, args):
    chunks = [
        {"choices": [{"delta": {"content": "好的，"}, "finish_reason": None}]},
        {"choices": [{"delta": {"tool_calls": [{"index": 0, "id": call_id, "type": "function", "function": {"name": name, "arguments": json.dumps(args)[:5]}}]}, "finish_reason": None}]},
        {"choices": [{"delta": {"tool_calls": [{"index": 0, "function": {"arguments": json.dumps(args)[5:]}}]}, "finish_reason": None}]},
        {"choices": [{"delta": {}, "finish_reason": "tool_calls"}]},
    ]
    return b"".join(sse(c) for c in chunks) + b"data: [DONE]\n\n"

def text_stream(text):
    out = b""
    for i in range(0, len(text), 6):
        out += sse({"choices": [{"delta": {"content": text[i:i+6]}, "finish_reason": None}]})
    out += sse({"choices": [{"delta": {}, "finish_reason": "stop"}]})
    return out + b"data: [DONE]\n\n"

class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass
    def do_POST(self):
        n = STATE["n"]
        STATE["n"] += 1
        body = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))) or b"{}")
        if n == 0:
            out = tool_call_stream("c1", "add_pattern", {"kind": "overlapping_circles", "r": 150, "cols": 3, "rows": 3})
        elif n == 1:
            out = tool_call_stream("c2", "list_regions", {"max_results": 8})
        elif n == 2:
            out = tool_call_stream("c3", "fill_region", {"x": 512, "y": 512, "color": "navy"})
        elif n == 3:
            out = tool_call_stream("c4", "fill_similar", {"x": 512, "y": 512, "color": "gold"})
        elif n == 4:
            out = tool_call_stream("c5", "fit_design", {})
        elif n == 5:
            out = tool_call_stream("c6", "add_motif", {"kind": "ring", "size": 470, "thickness": 24, "color": "gold"})
        elif n == 6:
            out = tool_call_stream("c7", "fit_design", {})
        elif n == 7:
            out = tool_call_stream("c8", "check_design", {})
        elif n == 8:
            out = tool_call_stream("c9", "preview", {})
        else:
            out = text_stream("这是一个用 **重叠圆阵** 构成的标志：中心区域用深蓝填充，周围相似的花瓣区域用金色，外面围一圈细环。需要我调整配色或密度吗？")
            STATE["n"] = 0
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(out)))
        self.end_headers()
        self.wfile.write(out)

if __name__ == "__main__":
    print(f"fake llm on http://127.0.0.1:{PORT}/v4/chat/completions", flush=True)
    HTTPServer(("127.0.0.1", PORT), H).serve_forever()
