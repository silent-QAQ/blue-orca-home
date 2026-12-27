#!/usr/bin/env python3
"""Local browser publisher for QQ Zone diaries and Xiaoheihe posts.

Input/output follows blue-orca's one-line JSON adapter protocol. The adapter uses
an existing Chromium profile so login remains in the user's browser profile.
It reports confirmed only after the page shows a post success state and a
platform identifier or stable post URL.
"""
import json
import os
import re
import sys
from pathlib import Path


def fail(message, status="rejected"):
    print(json.dumps({"request_id": REQUEST.get("request_id", ""),
                      "kind": REQUEST.get("kind", ""),
                      "target": REQUEST.get("target", ""),
                      "status": status, "error": message}, ensure_ascii=False), flush=True)
    raise SystemExit(0)


def visible_locator(page, selectors):
    for selector in selectors:
        loc = page.locator(selector)
        try:
            if loc.count() and loc.first.is_visible():
                return loc.first
        except Exception:
            continue
    return None


def click_text(page, candidates):
    for text in candidates:
        try:
            loc = page.get_by_text(text, exact=True).first
            if loc.is_visible():
                loc.click()
                return True
        except Exception:
            continue
    return False


def wait_ready(page, timeout=15000):
    page.wait_for_load_state("domcontentloaded", timeout=timeout)
    page.wait_for_timeout(1200)


def verify_qzone_account(context, expected):
    values = []
    for cookie in context.cookies(["https://qzone.qq.com", "https://i.qq.com", "https://user.qzone.qq.com"]):
        if cookie["name"].lower() in {"uin", "p_uin", "luin", "ptcz"}:
            values.append(cookie["value"])
    expected = str(expected)
    if not any(re.search(r"(?<!\d)" + re.escape(expected) + r"(?!\d)", value) for value in values):
        fail("浏览器会话未能核对 QQ 发布账号")


def publish_qzone(context, title, body, expected):
    verify_qzone_account(context, expected)
    page = context.pages[0] if context.pages else context.new_page()
    page.goto("https://i.qq.com/", wait_until="domcontentloaded", timeout=30000)
    wait_ready(page)
    if page.locator("iframe#login_frame").count():
        try:
            if page.locator("iframe#login_frame").first.is_visible():
                fail("QQ 空间要求登录")
        except Exception:
            pass
    if not click_text(page, ["日志", "写日志", "写日记", "日志管理"]):
        fail("QQ 空间页面未找到日志入口", "unknown")
    wait_ready(page)
    if not click_text(page, ["写日志", "新建日志", "发表日志", "写日记"]):
        fail("QQ 空间页面未找到新建日志入口", "unknown")
    wait_ready(page)
    title_input = visible_locator(page, [
        'input[placeholder*="标题"]', 'input[name*="title"]', 'input[id*="title"]',
        'textarea[placeholder*="标题"]'])
    body_input = visible_locator(page, [
        'textarea[placeholder*="正文"]', 'textarea[placeholder*="内容"]',
        '[contenteditable="true"]', 'iframe[title*="编辑"]', 'iframe'])
    if not title_input or not body_input:
        fail("QQ 空间日志编辑器结构未识别", "unknown")
    title_input.fill(title)
    if body_input.get_attribute("contenteditable") == "true":
        body_input.fill(body)
    elif body_input.evaluate("el => el.tagName.toLowerCase()") == "textarea":
        body_input.fill(body)
    else:
        frame = body_input.content_frame
        if not frame:
            fail("QQ 空间日志编辑器不可用", "unknown")
        editor = visible_locator(frame, ['body', '[contenteditable="true"]', 'textarea'])
        if not editor:
            fail("QQ 空间日志编辑器不可用", "unknown")
        editor.fill(body)
    if not click_text(page, ["发表", "发表日志", "保存并发表", "发布"]):
        fail("QQ 空间页面未找到发表按钮", "unknown")
    page.wait_for_timeout(1800)
    if re.search(r"/\d+/(blog|diary)/[^/?#]+", page.url):
        return page.url.rsplit("/", 1)[-1]
    fail("QQ 空间未确认日志已发表", "unknown")


def verify_heybox_account(page, expected):
    marker = os.environ.get("ORCA_HEYBOX_ACCOUNT_MARKER", "").strip() or str(expected).strip()
    if not marker:
        fail("请设置 ORCA_HEYBOX_ACCOUNT_MARKER 或小黑盒预期账号以核对登录账号")
    if not page.get_by_text(marker, exact=True).count():
        fail("浏览器会话与预期小黑盒账号不符")


def publish_heybox(context, title, body, expected):
    page = context.pages[0] if context.pages else context.new_page()
    page.goto("https://www.xiaoheihe.cn/app/bbs/", wait_until="domcontentloaded", timeout=30000)
    wait_ready(page)
    if page.locator("iframe#tcaptcha_iframe_dy").count():
        try:
            if page.locator("iframe#tcaptcha_iframe_dy").first.is_visible():
                fail("小黑盒要求安全验证")
        except Exception:
            pass
    verify_heybox_account(page, expected)
    if not click_text(page, ["发布", "发帖", "发布帖子", "写帖子", "新建帖子"]):
        fail("小黑盒页面未找到发帖入口", "unknown")
    wait_ready(page)
    title_input = visible_locator(page, [
        'input[placeholder*="标题"]', 'input[name*="title"]', 'input[id*="title"]'])
    body_input = visible_locator(page, [
        'textarea[placeholder*="正文"]', 'textarea[placeholder*="内容"]',
        '[contenteditable="true"]', 'iframe'])
    if not title_input or not body_input:
        fail("小黑盒发帖编辑器结构未识别", "unknown")
    title_input.fill(title)
    if body_input.get_attribute("contenteditable") == "true":
        body_input.fill(body)
    elif body_input.evaluate("el => el.tagName.toLowerCase()") == "textarea":
        body_input.fill(body)
    else:
        frame = body_input.content_frame
        editor = visible_locator(frame, ['body', '[contenteditable="true"]', 'textarea']) if frame else None
        if not editor:
            fail("小黑盒发帖编辑器不可用", "unknown")
        editor.fill(body)
    if not click_text(page, ["发布", "发布帖子", "提交"]):
        fail("小黑盒页面未找到提交按钮", "unknown")
    page.wait_for_timeout(1800)
    if re.search(r"/bbs/link/\d+", page.url):
        return page.url.rsplit("/", 1)[-1]
    fail("小黑盒未确认帖子已发布", "unknown")


REQUEST = json.loads(sys.stdin.readline())
if REQUEST.get("kind") not in {"qzone_diary", "heybox_post"}:
    fail("浏览器适配器只支持 QQ 空间日记和小黑盒新帖")
if REQUEST.get("target", "") != "":
    fail("新帖目标必须为空")
if not REQUEST.get("title", "").strip() or not REQUEST.get("body", "").strip():
    fail("标题和正文不能为空")
profile = os.environ.get("ORCA_BROWSER_PROFILE", "").strip()
if not profile or not Path(profile).is_absolute():
    fail("请设置 ORCA_BROWSER_PROFILE 为绝对路径")
try:
    from playwright.sync_api import sync_playwright
except Exception:
    fail("未安装 Python Playwright，无法启动浏览器适配器")

try:
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch_persistent_context(
            profile, headless=False, channel=os.environ.get("ORCA_BROWSER_CHANNEL", "msedge"),
            args=["--disable-notifications"], viewport={"width": 1280, "height": 900})
        try:
            if REQUEST["kind"] == "qzone_diary":
                receipt = publish_qzone(browser, REQUEST["title"], REQUEST["body"], REQUEST.get("expected_account", ""))
            else:
                receipt = publish_heybox(browser, REQUEST["title"], REQUEST["body"], REQUEST.get("expected_account", ""))
            print(json.dumps({"request_id": REQUEST["request_id"], "kind": REQUEST["kind"],
                              "target": REQUEST.get("target", ""), "status": "confirmed",
                              "receipt": receipt, "account": REQUEST.get("expected_account", "")}, ensure_ascii=False), flush=True)
        finally:
            browser.close()
except SystemExit:
    raise
except Exception as error:
    fail("浏览器操作异常：" + str(error)[:180], "unknown")
