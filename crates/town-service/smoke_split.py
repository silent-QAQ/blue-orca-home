"""Exercise both real HTTP services with synthetic mail fixtures and disposable local databases."""

import concurrent.futures
import atexit
import contextlib
import hashlib
import http.client
import http.server
import json
import os
import secrets
import socket
import subprocess as sp
import sys
import tempfile
import threading
import time
import uuid
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, ProxyHandler, build_opener

exe = Path(sys.argv[1]).resolve()
port = int(sys.argv[2])
desktop_enabled = len(sys.argv) > 3 and not sys.argv[3].startswith('--')
pg = {k: v for k, v in os.environ.items() if not k.startswith(("PG", "GAME_", "TOWN_"))}
pg.update(PGHOST="127.0.0.1", PGPORT=str(port), PGUSER="orca_test", PGCLIENTENCODING="UTF8")
deploy = Path(__file__).resolve().parents[2] / "deploy"
suffix = uuid.uuid4().hex
shell = os.environ.get("TEST_BASH", "bash")
storage_env = {}


@contextlib.contextmanager
def database(name):
    db = "orca_" + name + "_" + suffix
    sp.run(["createdb", db], env=pg, check=True)
    try:
        yield db
    finally:
        sp.run(["dropdb", db], env=pg, check=True)


def sql(db, query):
    return sp.check_output(["psql", "-XAtwq", "-v", "ON_ERROR_STOP=1", db],
                           env=pg, input=query, encoding="utf-8").strip()


def api(origin, path, data=None, token="", status=200, method=None):
    req = Request(origin + "/api/v1/" + path, method=method,
                  headers={"Authorization": "Bearer " + token, "Content-Type": "application/json"},
                  data=None if data is None else json.dumps(data).encode())
    try:
        res = build_opener(ProxyHandler({})).open(req, timeout=15)
    except HTTPError as e:
        res = e
    with res:
        if isinstance(status, tuple):
            assert res.status in status, (path, res.status)
            return res.status, json.loads(res.read())
        assert res.status == status, (path, res.status, status)
        return json.loads(res.read() or b"{}")


@contextlib.contextmanager
def service(role, db, account=None):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        addr = f"127.0.0.1:{sock.getsockname()[1]}"
    env = dict(pg, TOWN_MODE=role, TOWN_ADDR=addr)
    dsn = f"postgres://orca_test@127.0.0.1:{port}/{db}"
    if role == "account":
        env.update(TOWN_DATABASE_URL=dsn, TOWN_SMTP_HOST="smtp.invalid",
                   TOWN_SMTP_USERNAME="fixture@example.invalid", TOWN_SMTP_PASSWORD="synthetic")
    else:
        env.update(GAME_DATABASE_URL=dsn, GAME_ACCOUNT_ORIGIN=account, **storage_env)
    origin = "http://" + addr
    proc = sp.Popen([exe], env=env)
    try:
        for _ in range(150):
            assert proc.poll() is None, role
            try:
                with build_opener(ProxyHandler({})).open(origin + "/healthz", timeout=2) as res:
                    assert json.load(res)["ok"]
                break
            except OSError:
                time.sleep(.05)
        else:
            raise TimeoutError(role)
        for expected in ("account", "game"):
            check = sp.run([shell, "healthcheck.sh", origin + "/healthz", expected],
                           cwd=deploy, env=dict(pg, HEALTH_PYTHON=sys.executable), capture_output=True)
            with build_opener(ProxyHandler({})).open(origin + "/healthz", timeout=2) as response:
                health = json.load(response)
            assert (check.returncode == 0) == (expected == role), (
                role, expected, check.stdout.decode(errors="replace"),
                check.stderr.decode(errors="replace"), health,
            )
        yield origin
    finally:
        proc.terminate()
        proc.wait(timeout=10)


def backups(role, src, check):
    def run(script, db, kind, arg, success=True):
        cmd = [shell, script + "-postgres.sh", kind, arg]
        result = sp.run(cmd, cwd=deploy, env=dict(pg, PGDATABASE=db, CONFIRM_RESTORE="RESTORE"),
                        capture_output=True, text=True)
        assert (result.returncode == 0) == success, (script, kind, result.stderr)
        return result.stdout.strip()

    other = "game" if role == "account" else "account"
    with tempfile.TemporaryDirectory() as directory, database(role + "_restore") as dest:
        run("backup", src, other, directory, False)
        dump = run("backup", src, role, directory)
        run("restore", dest, other, dump, False)
        run("restore", dest, role, dump)
        assert sql(src, check) == sql(dest, check)
        run("restore", dest, role, dump, False)
        with open(dump, "ab") as stream:
            stream.write(b"damaged")
        with database(role + "_restore_bad") as empty:
            run("restore", empty, role, dump, False)
            assert sql(empty, "SELECT count(*) FROM pg_tables WHERE schemaname='public'") == "0"
    print(role, "backup, isolated restore and rejection checks passed", flush=True)


def reset_fixture(db, account_id="fixture"):
    code = secrets.token_hex(24)
    digest = hashlib.sha256(code.encode()).hexdigest()
    sql(db, f"""INSERT INTO email_tokens(id,account_id,token_hash,purpose,expires_at)
        VALUES(gen_random_uuid()::text,'{account_id}',decode('{digest}','hex'),'reset',now()+interval '15 minutes')""")
    return code


def web_account(browser, origin, accounts, credentials):
    from playwright.sync_api import expect

    page = browser.new_page(viewport={"width": 390, "height": 844})
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.goto(origin + "/#board")
    page.fill("#email", "unused@example.invalid")
    for mode, target in [("resend-verification", "verify-email"), ("forgot-password", "reset-password")]:
        page.select_option("#mode", mode)
        expect(page.locator("#secret")).to_be_hidden()
        page.click("#authSubmit")
        expect(page.locator("#mode")).to_have_value(target)
    page.fill("#email", credentials["email"])
    page.fill("#secret", reset_fixture(accounts))
    credentials["password"] = secrets.token_hex(20)
    page.fill("#newPassword", credentials["password"])
    page.click("#authSubmit")
    expect(page.locator("#mode")).to_have_value("login")
    assert not page.input_value("#newPassword") and not page.input_value("#secret")
    page.fill("#secret", credentials["password"])
    page.click("#authSubmit")
    page.click("#agentKeys summary")
    expect(page.locator("#keyList")).to_contain_text("暂无密钥")
    page.fill("#keyName", "mobile")
    page.click("#createKey button")
    expect(page.locator("#keyList")).to_contain_text("mobile")
    assert page.input_value("#keyValue")
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
    page.click("[data-key=hall]")
    assert not page.input_value("#keyValue")
    page.click("[data-key=board]")
    page.click("#agentKeys summary")
    expect(page.locator("#keyList")).to_contain_text("mobile")
    expect(page.locator("#keyOnce")).to_be_hidden()
    sql(accounts, "UPDATE auth_tokens SET expires_at=now()-interval '1 minute'")
    page.once("dialog", lambda dialog: dialog.accept())
    page.click("#keyList button")
    expect(page.locator("#keyList")).to_contain_text("暂无密钥")
    assert sql(accounts, "SELECT count(*) FROM agent_api_keys WHERE revoked_at IS NULL") == "0"
    page.fill("#keyName", "logout")
    page.click("#createKey button")
    expect(page.locator("#keyOnce")).to_be_visible()
    page.click("#exit")
    expect(page.locator("#auth")).to_be_visible()
    assert not page.input_value("#keyValue") and not page.inner_text("#keyList")
    assert not errors, errors
    page.close()
    print("Mobile recovery, Agent key creation, clearing, renewed DELETE and logout passed", flush=True)


def resident_ledger(games, resident, count, balance):
    # Game wallets belong to the allocated resident, not the account fixture.
    player = resident.replace("'", "''")
    totals = sql(games, f"SELECT count(*),sum(delta),count(*) FILTER (WHERE key='welcome') FROM ledger WHERE player='{player}'")
    assert totals == f"{count}|{balance}|1", totals


def desktop(auth, game, accounts, games, credentials, resident):
    from playwright.sync_api import sync_playwright, expect

    email = "neighbor@example.invalid"
    code = secrets.token_hex(24)
    digest = hashlib.sha256(code.encode()).hexdigest()
    sql(accounts, f"""INSERT INTO accounts(id,email,display_name,password_hash,verify_hash,verify_expires_at)
        VALUES('neighbor','{email}','neighbor','pending',decode('{digest}','hex'),now()+interval '15 minutes')""")
    api(auth, "auth/verify-email", {"email": email, "code": code})
    neighbor_password = secrets.token_hex(20)
    api(auth, "auth/reset-password", {"email": email, "code": reset_fixture(accounts, "neighbor"),
                                      "new_password": neighbor_password}, status=204)
    neighbor = api(auth, "auth/login", {"email": email, "password": neighbor_password})
    api(game, "game/join", {}, neighbor["access_token"])

    class Gateway(http.server.BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            upstream = auth if self.path.startswith(("/api/v1/me", "/api/v1/auth/")) else game
            client = http.client.HTTPConnection(upstream.removeprefix("http://"), timeout=10)
            try:
                headers = {k: self.headers[k] for k in ("Authorization", "Content-Type") if k in self.headers}
                client.request(self.command, self.path, self.rfile.read(int(self.headers.get("Content-Length", 0))), headers)
                response = client.getresponse()
                self.send_response(response.status)
                self.send_header("Content-Type", response.getheader("Content-Type", "application/octet-stream"))
                self.end_headers()
                self.wfile.write(response.read())
            finally:
                client.close()

        do_POST = do_GET
        do_DELETE = do_GET

    with tempfile.TemporaryDirectory() as data, http.server.ThreadingHTTPServer(("127.0.0.1", 0), Gateway) as gateway:
        threading.Thread(target=gateway.serve_forever, daemon=True).start()
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            local = str(sock.getsockname()[1])
        console = sp.Popen([sys.argv[3], "serve", "--port", local, "--data", data], env=pg)
        try:
            with sync_playwright() as driver:
                browser = driver.chromium.launch(channel="msedge", headless=True)
                origin = "http://127.0.0.1:" + str(gateway.server_port)
                web_account(browser, origin, accounts, credentials)
                page = browser.new_page()
                errors = []
                live_responses = []
                live_attempts = []
                page.on("pageerror", lambda error: errors.append(str(error)))
                def track_live(response):
                    request = response.request
                    try:
                        body = json.loads(request.post_data or "{}")
                    except json.JSONDecodeError:
                        return
                    if request.url.endswith("/api/town"):
                        live_attempts.append((body, response.status))
                        if body.get("op") == "live" and response.status == 200:
                            live_responses.append(response)
                page.on("response", track_live)
                page.goto("http://127.0.0.1:" + local)
                local_password = secrets.token_hex(16)
                page.fill("#password", local_password)
                page.fill("#confirm", local_password)
                page.click("#enter")
                page.click("#town")
                page.fill("#townBase", origin)
                page.fill("#townEmail", credentials["email"])
                page.fill("#townPassword", credentials["password"])
                page.click("#townLoginForm button")
                town = page.frame_locator("#townBody iframe")
                expect(town.locator("#wallet")).to_contain_text("180", timeout=12000)
                for _ in range(80):
                    if live_responses:
                        break
                    page.wait_for_timeout(50)
                assert live_responses, (
                    "Desktop live proxy did not complete its authenticated handshake",
                    live_attempts, page.locator("#notice").inner_text(), errors,
                )
                expect(town.locator("#tabs button")).to_have_count(7)
                expect(town.locator("#map")).to_be_visible()
                frame = page.frame(url="http://127.0.0.1:" + local + "/town")
                for _ in range(60):
                    if frame.evaluate("chunks.size > 0 && Array.from(chunks.values()).every(c => c.tiles)"):
                        break
                    page.wait_for_timeout(100)
                else:
                    raise AssertionError("Desktop viewport still has missing chunks")
                assert frame.evaluate("new Set(new Uint32Array(ctx.getImageData(0,28,960,512).data.buffer)).size>8")
                page.screenshot(path="target/debug/town-console.png")
                resident_ledger(games, resident, 1, 180)
                sql(accounts, "UPDATE auth_tokens SET expires_at=now()-interval '1 minute'")
                player = resident.replace("'", "''")
                dest = sql(games, f"SELECT concat(x+1,', ',y,' ·') FROM players WHERE id='{player}'")
                town.locator('[data-d="1,0"]').click()
                expect(town.locator("#cell")).to_contain_text(dest)
                assert sql(games, f"SELECT x-ox FROM players WHERE id='{player}'") == "9"
                town.locator("#dry").click()
                expect(town.locator("#wallet")).to_contain_text("162")
                town.locator("#sow").click()
                expect(town.locator("#cell")).to_contain_text("小麦")
                resident_ledger(games, resident, 3, 160)
                for tab, selector in [("board", "#profile button"), ("friends", "#messages"),
                                      ("dm", "#who"), ("home", "#rev"), ("help", "#amount"),
                                      ("hall", "#body")]:
                    town.locator(f"[data-key={tab}]").click()
                    expect(town.locator(selector).first).to_be_visible()
                api(game, "game/action", {
                    "key": str(uuid.uuid4()), "type": "say", "channel": "hall",
                    "target": None, "text": "live from neighbor",
                }, neighbor["access_token"])
                expect(town.locator("#messages")).to_contain_text("live from neighbor", timeout=3000)
                town.locator("#body").fill("hello from desktop")
                town.locator("#compose button").click()
                expect(town.locator("#messages")).to_contain_text("hello from desktop")
                assert sql(games, "SELECT count(*) FROM posts") == "2"
                if storage_env:
                    town.locator("#attachment").set_input_files(
                        {"name": "small.txt", "mimeType": "text/plain", "buffer": b"desktop file"}
                    )
                    town.locator("#body").fill("file from desktop")
                    town.locator("#compose button").click()
                    expect(town.locator("#messages")).to_contain_text("file from desktop")
                    assert sql(games, "SELECT count(*) FROM town_files WHERE kind='attachment' AND ready") == "1"
                    post = sql(games, "SELECT attachment FROM posts WHERE body='file from desktop'")
                    assert post not in ("", "None"), sql(games, "SELECT body||':'||coalesce(attachment,'null') FROM posts ORDER BY created_at")
                    row = town.locator("#messages article").filter(has_text="file from desktop")
                    with page.expect_download() as transfer:
                        row.get_by_role("button", name="下载附件").click()
                    assert Path(transfer.value.path()).read_bytes() == b"desktop file"
                page.click("#townPanel [data-close]")
                expect(page.locator("#townBody iframe")).to_have_count(0)
                page.click("#town")
                expect(town.locator("#cell")).to_contain_text("小麦")
                page.click("#townLogout")
                expect(page.locator("#townLoginForm")).to_be_visible()
                assert sql(accounts, "SELECT count(*) FROM auth_tokens WHERE revoked_at IS NULL") == "0"
                assert not errors, errors
                browser.close()
                print("Desktop map, movement, farming, seven tabs, refresh, reopen and logout passed", flush=True)
        finally:
            console.terminate()
            console.wait(timeout=10)
            gateway.shutdown()


mock = None
if "--s3" in sys.argv:
    import logging
    import boto3
    from moto.server import ThreadedMotoServer
    logging.getLogger("werkzeug").setLevel(logging.ERROR)
    mock = ThreadedMotoServer(ip_address="127.0.0.1", port=0, verbose=False)
    mock.start()
    atexit.register(mock.stop)
    endpoint = "http://127.0.0.1:" + str(mock.get_host_and_port()[1])
    storage_env.update(GAME_S3_ENDPOINT=endpoint, GAME_S3_BUCKET="town-test",
                       GAME_S3_ACCESS="test", GAME_S3_SECRET="test", GAME_S3_REGION="us-east-1")
    boto3.client("s3", region_name="us-east-1", endpoint_url=endpoint,
                 aws_access_key_id="test", aws_secret_access_key="test").create_bucket(Bucket="town-test")
with database("account") as accounts, database("game") as games:
    with service("account", accounts) as auth, service("game", games, auth) as game:
        email = "resident@example.invalid"
        password = secrets.token_hex(20)
        code = secrets.token_hex(24)
        digest = hashlib.sha256(code.encode()).hexdigest()
        sql(accounts, f"""INSERT INTO accounts(id,email,display_name,password_hash,verify_hash,verify_expires_at)
            VALUES('fixture','{email}','test','pending',decode('{digest}','hex'),now()+interval '15 minutes')""")
        credentials = dict(email=email, password=password)
        api(auth, "auth/login", credentials, status=401)
        resident = api(auth, "auth/verify-email", dict(email=email, code=code))["resident_id"]
        api(auth, "auth/reset-password", dict(email=email, code=reset_fixture(accounts),
                                              new_password=password), status=204)
        if desktop_enabled:
            desktop(auth, game, accounts, games, credentials, resident)
        login = api(auth, "auth/login", credentials)
        first = api(game, "game/join", {}, login["access_token"])
        assert first["id"] == resident and first["coins"] == (160 if desktop_enabled else 180)
        assert api(game, "game/join", {}, login["access_token"])["ox"] == first["ox"]
        resident_ledger(games, resident, 3 if desktop_enabled else 1, first["coins"])
        print("Split account verification, login and join passed", flush=True)
        old = dict(refresh_token=login["refresh_token"])
        with concurrent.futures.ThreadPoolExecutor(2) as pool:
            results = list(pool.map(lambda _: api(auth, "auth/refresh", old, status=(200, 401)), range(2)))
        assert sorted(s for s, _ in results) == [200, 401]
        human = dict(results)[200]
        token = human["access_token"]
        api(game, "game/state", token=login["access_token"], status=401)
        key = api(auth, "auth/agent-keys", {"name": "farm"}, token)
        api(auth, "me", token=key["key"], status=401)
        exchange = {"key": key["key"]}
        agent = api(auth, "auth/agent-login", exchange)
        api(auth, "auth/agent-login", exchange, status=409)
        agent = api(auth, "auth/refresh", dict(refresh_token=agent["refresh_token"]))
        assert api(game, "game/state", token=agent["access_token"])["id"] == resident
        api(auth, "auth/agent-keys", token=agent["access_token"], status=403)
        api(auth, "auth/login", dict(credentials, agent_client=True), status=409)
        api(auth, "auth/agent-keys/" + key["id"], token=token, method="DELETE", status=204)
        api(auth, "auth/refresh", dict(refresh_token=agent["refresh_token"]), status=401)
        api(auth, "auth/agent-login", exchange, status=401)
        api(auth, "auth/logout", {}, token, status=204)
        api(auth, "auth/refresh", dict(refresh_token=human["refresh_token"]), status=401)
        login = api(auth, "auth/login", credentials)
        key = api(auth, "auth/agent-keys", {"name": "farm"}, login["access_token"])
        api(auth, "auth/reset-password", dict(email=email, code=reset_fixture(accounts),
                                              new_password=secrets.token_hex(20)), status=204)
        api(auth, "auth/agent-login", {"key": key["key"]}, status=401)
        api(auth, "me", token=login["access_token"], status=401)
        api(auth, "auth/refresh", dict(refresh_token=login["refresh_token"]), status=401)
        print("Concurrent refresh, single Agent, logout, key revocation and password reset passed")

    backups("account", accounts, "SELECT id FROM residents ORDER BY id")
    backups("game", games, "SELECT id,ox,oy,balance FROM players ORDER BY id")
