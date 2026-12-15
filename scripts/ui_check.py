"""脚本化界面检查：用 gpui-kit 的 driver 驱动真实的 OneLogo 窗口。

driver 只在 debug 构建里启动，并且需要 `ui-driver` feature。流程：

1. `cargo build --features ui-driver`
2. 在 target/ui-check/ 下准备一个独立的数据目录，通过 ONELOGO_DATA_DIR 交给应用：
   里面只有一份指向本地假模型的设置，检查过程不读写你自己的 ~/.onelogo
3. 起假模型服务（scripts/fake_llm.py），启动应用，把命令逐行写进它的标准输入，
   每条命令核对一行 JSON 回复

Windows 上 driver 不能截图，所以这里核对的是元素、状态和落到磁盘上的结果；
外观仍需人工看一眼。

用法：
    python scripts/ui_check.py             编译并检查
    python scripts/ui_check.py --no-build  跳过编译
"""

import argparse
import json
import os
import queue
import shutil
import socket
import subprocess
import sys
import threading
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
WORK = ROOT / "target" / "ui-check"
DATA = WORK / "data"
LOGOS = DATA / "logos"
EXE = ROOT / "target" / "debug" / ("onelogo.exe" if os.name == "nt" else "onelogo")
SETTINGS = DATA / "settings.json"

REQUEST = "为一家茶饮品牌设计 logo"
# 假模型最后一条回复的结尾（scripts/fake_llm.py），看到它就说明整个回合跑完了
TURN_END = "需要我调整配色或密度吗"


class Failure(Exception):
    pass


class Driver:
    """写一行命令到应用的标准输入，读回一行 JSON 回复。"""

    def __init__(self, env, log_path):
        self._log = log_path.open("w", encoding="utf-8")
        self.extra = []  # 应用自己打印的行（不是 driver 的回复）
        self._proc = subprocess.Popen(
            [str(EXE)],
            cwd=str(ROOT),
            env=env,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=self._log,
            text=True,
            encoding="utf-8",
            errors="replace",
            bufsize=1,
        )
        self._lines = queue.Queue()
        threading.Thread(target=self._pump, daemon=True).start()

    def _pump(self):
        for line in self._proc.stdout:
            self._lines.put(line.rstrip("\r\n"))
        self._lines.put(None)

    def send(self, command, timeout=30.0):
        """执行一条命令；回复出错时抛异常，并把回复里列出的可见元素一并带上。"""
        if self._proc.poll() is not None:
            raise Failure(f"应用已经退出（退出码 {self._proc.returncode}），无法执行：{command}")
        self._proc.stdin.write(command + "\n")
        self._proc.stdin.flush()
        reply = self._reply(command, timeout)
        if not reply.get("ok"):
            raise Failure(f"{command} 失败：{reply.get('error')}")
        return reply

    def _reply(self, command, timeout):
        deadline = time.monotonic() + timeout
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise Failure(f"等待回复超时：{command}")
            line = self._lines.get(timeout=remaining)
            if line is None:
                raise Failure(f"应用在执行 {command} 之前或期间退出了")
            try:
                reply = json.loads(line)
            except ValueError:
                self.extra.append(line)
                continue
            if isinstance(reply, dict) and "ok" in reply:
                return reply
            self.extra.append(line)

    def quit(self):
        try:
            self.send("quit", timeout=10)
        except Exception:
            pass
        try:
            self._proc.stdin.close()
        except Exception:
            pass
        try:
            self._proc.wait(timeout=15)
        except subprocess.TimeoutExpired:
            self._proc.kill()
            self._proc.wait(timeout=10)
        self._log.close()


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def wait_for_port(port, seconds=15):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=1):
                return
        except OSError:
            time.sleep(0.1)
    raise Failure(f"假模型服务没有在端口 {port} 上启动")


def prepare(port):
    """独立的数据目录：只有一份指向假模型的设置和一个空的工作区。"""
    if WORK.exists():
        shutil.rmtree(WORK)
    LOGOS.mkdir(parents=True)
    SETTINGS.write_text(
        json.dumps(
            {
                "base_url": f"http://127.0.0.1:{port}/v4",
                "model": "fake",
                "api_key": "x",
                "max_tool_rounds": 200,
                "temperature": 0.6,
                "workspaces": [LOGOS.as_posix()],
                "show_files": True,
                "chat_simple": False,
                "last_opened": None,
                "theme": "Light",
            },
            ensure_ascii=False,
            indent=2,
        )
        + "\n",
        encoding="utf-8",
    )


def app_env(port):
    env = {k: v for k, v in os.environ.items() if k.upper() not in PROXY_VARS}
    env.update(
        {
            # 设置文件是唯一的模型配置来源：不让外面的环境变量改写它
            "ONELOGO_DATA_DIR": str(DATA),
            "GPUI_KIT_DRIVER": "stdin",
            "GPUI_KIT_DRIVER_SIZE": "1280x800",
            # 自动更新检查走一个不存在的代理（失败后静默），本地假模型不经过代理
            "HTTPS_PROXY": "http://127.0.0.1:9",
            "NO_PROXY": "127.0.0.1,localhost",
        }
    )
    for name in ("ONELOGO_API_KEY", "ONELOGO_BASE_URL", "ONELOGO_MODEL"):
        env.pop(name, None)
    return env


PROXY_VARS = {
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
}


def saved_settings():
    return json.loads(SETTINGS.read_text(encoding="utf-8"))


class Check:
    def __init__(self, driver):
        self.driver = driver
        self.passed = 0
        self.failed = 0

    def that(self, name, ok, detail=""):
        if ok:
            self.passed += 1
            print(f"  通过  {name}")
        else:
            self.failed += 1
            print(f"  失败  {name}" + (f"：{detail}" if detail else ""))
        return ok

    def find(self, selector):
        return self.driver.send(f"find {selector}")["elements"]

    def count(self, selector):
        return len(self.find(selector))

    def button(self, label):
        return self.find(f'role:button label:"{label}"')


    def wait_window(self):
        deadline = time.monotonic() + 60
        while time.monotonic() < deadline:
            if self.driver._proc.poll() is not None:
                raise Failure(f"应用启动后立即退出了（退出码 {self.driver._proc.returncode}）")
            try:
                windows = self.driver.send("windows", timeout=10)["windows"]
            except Failure:
                time.sleep(0.3)
                continue
            if windows:
                return windows
            time.sleep(0.3)
        raise Failure("60 秒内窗口没有打开")

    def wait_until(self, predicate, seconds, what):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            if predicate():
                return True
            time.sleep(0.25)
        raise Failure(f"{seconds} 秒内没有等到：{what}")


def label_selector(label, role="button"):
    return f'role:{role} label:"{label}"'


SETTINGS_FIELDS = {
    "模型地址": "settings-base-url",
    "模型": "settings-model",
    "API Key": "settings-api-key",
    "最大工具轮数": "settings-max-rounds",
    "温度": "settings-temperature",
    "附加请求参数": "settings-extra-body",
}

# 对话面板上思考进度行的角色与标签前缀（scripts/ui_check.py 靠它们找到这一行）
THINKING = "role:status"


def request_log():
    """请求日志里的全部记录（每次请求一行 JSON）。"""
    path = DATA / "logs" / "llm.log"
    if not path.exists():
        return []
    return [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines() if line.strip()]


def run_checks(check):
    d, that = check.driver, check.that

    # ---- 启动：窗口、工具栏、对话面板 ------------------------------------
    windows = check.wait_window()
    that("应用打开一个窗口", len(windows) == 1, f"窗口：{windows}")
    that("设置按钮有名称", check.count(label_selector("设置")) == 1)
    that("对话输入框存在", check.count("id:chat-input") == 1)
    that("空白草稿给出示例需求", check.count(label_selector("为户外运动品牌设计标志，要有动感")) == 1)
    toolbar = [
        "新建 logo",
        "显示 / 隐藏文件面板 (Ctrl+Shift+F)",
        "选择 / 点区域填色 (V)",
        "画圆：从圆心拖出半径 (C)",
        "导出：SVG / PNG / 复制 SVG",
        "适配画板：避开悬浮工具栏/属性面板/对话等 (Ctrl+0)",
    ]
    for label in toolbar:
        that(f"工具栏：{label.split('：')[0].split(' (')[0]}", check.count(label_selector(label)) == 1)
    undo = check.button("撤销 (Ctrl+Z)")
    that("空白草稿不能撤销", len(undo) == 1 and undo[0]["disabled"] is True, f"{undo}")

    # ---- 快捷键：不先点击窗口就能用 --------------------------------------
    d.send("key ctrl-shift-m")
    check.wait_until(lambda: saved_settings()["theme"] == "Dark", 5, "切换到深色")
    that("启动后直接按 Ctrl+Shift+M 切换到深色", True)
    d.send("key ctrl-shift-m")
    check.wait_until(lambda: saved_settings()["theme"] == "Light", 5, "切换回浅色")
    that("再按一次回到浅色", True)

    d.send("key ctrl-shift-f")
    check.wait_until(lambda: check.count(label_selector("新建 logo")) == 0, 5, "文件面板隐藏")
    that("Ctrl+Shift+F 隐藏文件面板", True)
    d.send("key ctrl-shift-f")
    check.wait_until(lambda: check.count(label_selector("新建 logo")) == 1, 5, "文件面板显示")
    that("再按一次显示文件面板", True)

    # ---- 对话简易模式 ----------------------------------------------------
    simple = "对话简易模式：收起面板，画布底部胶囊输入"
    back = "切回完整对话面板"
    d.send(f"click {label_selector(simple)}")
    that("切到简易模式后按钮变为「切回完整对话面板」", check.count(label_selector(back)) == 1)
    that("简易模式的输入框存在", check.count("id:simple-chat-input") == 1)
    d.send(f"click {label_selector(back)}")
    that("切回完整面板", check.count(label_selector(simple)) == 1)

    # ---- 一次对话回合（假模型） ------------------------------------------
    # 工作区行上的「新建 logo」只在悬停时显示：先把指针移过去
    new_logo = check.button("新建 logo")[0]["bounds"]
    d.send(f"move {new_logo['x'] + new_logo['width'] / 2:.0f} {new_logo['y'] + new_logo['height'] / 2:.0f}")
    d.send("frame 3")
    d.send(f"click {label_selector('新建 logo')}")
    d.send("click id:chat-input")
    d.send(f"type {REQUEST}")
    d.send("key enter")

    # 假模型在选定方向后的那一轮先慢慢推理：面板上应出现思考进度，并且字数在增长
    check.wait_until(lambda: check.count(THINKING) == 1, 10, "思考进度出现")
    first = check.find(THINKING)[0]["label"]
    that("模型推理时面板显示思考进度", first.startswith("正在思考"), first)

    def thinking_grew():
        found = check.find(THINKING)
        return bool(found) and found[0]["label"] != first
    check.wait_until(thinking_grew, 10, "思考进度增长")
    second = check.find(THINKING)[0]["label"]
    that("思考进度随推理更新", second.startswith("正在思考") and second != first, second)

    def turn_finished():
        # 回合结束时才把这一轮的消息写进会话文件
        return any(
            TURN_END in path.read_text(encoding="utf-8")
            for path in (DATA / "sessions").glob("*.jsonl")
        )
    check.wait_until(turn_finished, 30, "对话回合结束")
    that("对话回合跑完，会话历史写盘", True)
    that("回答开始后思考进度去掉", check.count(THINKING) == 0, f"{check.find(THINKING)}")
    log = request_log()
    that("每次请求都在请求日志里留下一行", len(log) >= 13 and all(r.get("status") == 200 for r in log), f"{len(log)} 行：{log[:1]}")
    reasoning = [r for r in log if r.get("reasoning_chars", 0) > 0]
    that(
        "请求日志记下推理字数、工具调用和耗时",
        len(reasoning) == 1 and reasoning[0]["tool_calls"] == 1 and reasoning[0]["reasoning_s"] <= reasoning[0]["total_s"],
        f"{reasoning}",
    )
    that(
        "请求日志不记对话内容和密钥",
        all(REQUEST not in json.dumps(r, ensure_ascii=False) and "api_key" not in r for r in log),
    )
    that(
        "第一句话落成以需求命名的 logo 文件",
        any(p.name.startswith("为一家茶饮品牌设计") for p in LOGOS.glob("*.onelogo.json")),
        f"{[p.name for p in LOGOS.glob('*')]}",
    )
    undo = check.button("撤销 (Ctrl+Z)")
    that("整个回合是一步可撤销的操作", len(undo) == 1 and undo[0]["disabled"] is not True, f"{undo}")
    that("发出第一句话后示例需求收起", check.count(label_selector("为户外运动品牌设计标志，要有动感")) == 0)

    # ---- Ctrl+N：新草稿，对话清空 ----------------------------------------
    d.send("key ctrl-n")
    check.wait_until(lambda: check.count(label_selector("为户外运动品牌设计标志，要有动感")) == 1, 5, "回到空白草稿")
    that("Ctrl+N 回到空白草稿（对话清空、示例需求重新出现）", True)

    # ---- 设置弹窗：导航、校验、保存 -------------------------------------
    d.send(f"click {label_selector('设置')}")
    that("打开设置后能看到三个导航项", all(check.count(label_selector(n)) == 1 for n in ("通用", "模型", "关于")))
    d.send(f"click {label_selector('模型')}")
    that("模型页有「保存」「取消」", check.count(label_selector("保存")) == 1 and check.count(label_selector("取消")) == 1)
    that(
        "模型页有 6 个输入框",
        all(check.count(f"id:{element}") == 1 for element in SETTINGS_FIELDS.values()),
        f"{ {name: check.count(f'id:{element}') for name, element in SETTINGS_FIELDS.items()} }",
    )

    # 模型名清空、附加请求参数不是 JSON 对象：保存应当被拦下，并且不写设置文件
    d.send(f"click id:{SETTINGS_FIELDS['模型']}")
    d.send("key ctrl-a")
    d.send("key backspace")
    d.send(f"click id:{SETTINGS_FIELDS['附加请求参数']}")
    d.send('type {"reasoning_effort": nope}')
    d.send(f"click {label_selector('保存')}")
    time.sleep(0.5)
    that("有填写错误时保存，弹窗不关闭", check.count(label_selector("保存")) == 1)
    that("有填写错误时保存，设置不被改写", saved_settings()["model"] == "fake", saved_settings()["model"])

    # 只改好模型名：附加请求参数仍然不对，还是不能保存
    d.send(f"click id:{SETTINGS_FIELDS['模型']}")
    d.send("type fake-2")
    d.send(f"click {label_selector('保存')}")
    time.sleep(0.5)
    that("附加请求参数不是 JSON 对象时保存，弹窗不关闭", check.count(label_selector("保存")) == 1)
    that("附加请求参数不对时不写设置文件", saved_settings()["model"] == "fake", saved_settings()["model"])

    d.send(f"click id:{SETTINGS_FIELDS['附加请求参数']}")
    d.send("key ctrl-a")
    d.send('type {"reasoning_effort":"none"}')
    d.send(f"click {label_selector('保存')}")
    check.wait_until(lambda: check.count(label_selector("保存")) == 0, 5, "设置弹窗关闭")
    time.sleep(0.8)  # 等弹窗的遮罩淡出
    that("全部填对后保存，弹窗关闭", True)
    that("新模型名写入设置文件", saved_settings()["model"] == "fake-2", saved_settings()["model"])
    that(
        "附加请求参数写入设置文件",
        saved_settings().get("extra_body") == '{"reasoning_effort":"none"}',
        saved_settings().get("extra_body"),
    )


def main():
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    parser = argparse.ArgumentParser(description="用 gpui-kit driver 驱动真实的 OneLogo 窗口做界面检查")
    parser.add_argument("--no-build", action="store_true", help="跳过 cargo build")
    args = parser.parse_args()

    if not args.no_build:
        print("编译（--features ui-driver）…")
        subprocess.run(
            ["cargo", "build", "--features", "ui-driver"],
            cwd=str(ROOT),
            check=True,
        )
    if not EXE.exists():
        raise Failure(f"找不到 {EXE}，请先编译")

    port = free_port()
    prepare(port)
    fake = subprocess.Popen(
        [sys.executable, "-I", str(ROOT / "scripts" / "fake_llm.py"), str(port)],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    driver = None
    try:
        wait_for_port(port)
        driver = Driver(app_env(port), WORK / "app-stderr.log")
        check = Check(driver)
        run_checks(check)
        print(f"\n{check.passed} 项通过，{check.failed} 项失败。日志：{WORK / 'app-stderr.log'}")
        return 1 if check.failed else 0
    except Failure as e:
        print(f"\n中断：{e}")
        if driver is not None:
            print(f"日志：{WORK / 'app-stderr.log'}")
        return 1
    finally:
        if driver is not None:
            driver.quit()
        fake.terminate()
        try:
            fake.wait(timeout=5)
        except subprocess.TimeoutExpired:
            fake.kill()


if __name__ == "__main__":
    try:
        sys.exit(main())
    except subprocess.CalledProcessError as e:
        print(f"\n命令失败（退出码 {e.returncode}）：{' '.join(map(str, e.cmd))}")
        sys.exit(1)
