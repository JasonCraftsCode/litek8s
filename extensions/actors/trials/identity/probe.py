"""Runs in a throwaway network namespace. Sends credentials only to the local test process."""

import base64
import hashlib
import json
import secrets
import ssl
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

from playwright.sync_api import sync_playwright

cfg = json.load(sys.stdin)
base = cfg["issuer"]
tls = ssl.create_default_context(cafile="/tmp/ca.pem")
api, mcp, cluster = cfg["resources"]
callback = cfg["callback"]


def require(ok, msg):
    if not ok:
        raise RuntimeError(msg)


def call(path, *, value=None, form=None, expected=200):
    headers = {}
    data = None
    method = "POST" if path == "/oidc/rotate_jwk" else "GET"
    if form is None:
        headers["Authorization"] = cfg["admin"]
        if value:
            data = json.dumps(value).encode()
            headers["Content-Type"] = "application/json"
            method = "PUT"
    else:
        data = urllib.parse.urlencode(form).encode()
        method = "POST"
    req = urllib.request.Request(base + path, headers=headers, method=method, data=data)
    try:
        response = urllib.request.urlopen(req, context=tls, timeout=8)
    except urllib.error.HTTPError as error:
        response = error
    require(
        response.status == expected,
        f"unexpected status: {method} {path} -> {response.status}",
    )
    if path == "/oidc/rotate_jwk":
        return None
    return json.load(response)


def b64(data):
    return base64.urlsafe_b64encode(data).decode().rstrip("=")


credentials = {}


def check_token(result, client, resource, person):
    token = result["access_token"]
    header, claims, _ = token.split(".")
    decode = lambda part: json.loads(base64.urlsafe_b64decode(part + "=="))
    h = decode(header)
    c = decode(claims)
    require(
        h["typ"] == "at+jwt" and c["iss"] == base + "/" and c["client_id"] == client,
        "wrong access credential",
    )
    require(c["aud"] in [resource, [resource]], "audience overlap")
    if person:
        require(c["sub"] == person, "changed subject")
    require(
        not c.get("groups") or "temporary" not in c["groups"],
        "removed group reappeared",
    )
    key = client if person != cfg["key_user"] else "reviewer"
    credentials[key + ":" + resource] = token
    if person == cfg["user"] and resource == api:
        credentials["id"] = result["id_token"]
    return {
        "aud": resource,
        "type": h["typ"],
        "alg": h["alg"],
        "scope": c["scope"],
        "amr": c.get("amr"),
        "acr": c.get("acr"),
    }


def password_login(page, email):
    login_field = page.locator('input[name="email"]')
    login_field.fill(email)
    login_field.press("Enter")
    password = page.locator('input[name="password"]')
    password.fill(cfg["password"])
    password.press("Enter")


def authenticator(page):
    session = page.context.new_cdp_session(page)
    session.send("WebAuthn.enable")
    options = {
        "protocol": "ctap2",
        "transport": "internal",
        "hasResidentKey": True,
        "hasUserVerification": True,
        "isUserVerified": True,
        "automaticPresenceSimulation": True,
    }
    key = session.send("WebAuthn.addVirtualAuthenticator", {"options": options})
    private = Path("/tmp/test-passkey")
    if private.exists():
        session.send(
            "WebAuthn.addCredential",
            {**key, "credential": json.loads(private.read_text())},
        )
    else:
        require(cfg["configure"], "missing authenticator")
        page.goto(base + "/account")
        password_login(page, "key@localhost")
        page.get_by_role("button", name="MFA", exact=True).click()
        page.get_by_role("button", name="Register New Passkey").click()
        dialog = page.get_by_role("dialog")
        dialog.locator('input[name="password"]').fill(cfg["password"])
        dialog.get_by_role("button", name="Authenticate").click()
        page.get_by_role("textbox", name="Passkey Name").fill("Fixture")
        page.get_by_role("button", name="Register", exact=True).click()
        page.get_by_role("article").filter(has_text="Fixture").wait_for()
        page.goto("about:blank")
        page.context.clear_cookies()

    def save():
        credentials = session.send("WebAuthn.getCredentials", key)["credentials"]
        require(
            len(credentials) == 1 and credentials[0]["isResidentCredential"],
            "missing resident passkey",
        )
        private.touch(mode=0o600, exist_ok=True)
        private.write_text(json.dumps(credentials[0]))

    return save


def login(browser, client, resource, *, passkey=False, substitute=None):
    verifier = secrets.token_urlsafe(48)
    state = secrets.token_hex(16)
    query = {
        "client_id": client,
        "redirect_uri": callback,
        "response_type": "code",
        "scope": "openid actors:review"
        if passkey
        else "openid profile"
        if client == "kubernetes"
        else "openid profile groups actors:read actors:propose",
        "resource": resource,
        "code_challenge": b64(hashlib.sha256(verifier.encode()).digest()),
        "code_challenge_method": "S256",
        "state": state,
        "nonce": secrets.token_hex(16),
    }
    page = browser.new_page()
    page.set_default_timeout(10000)
    if passkey:
        save = authenticator(page)
    page.route(
        callback + "*", lambda route: route.fulfill(status=200, body="completed")
    )
    page.goto(base + "/oidc/authorize?" + urllib.parse.urlencode(query))
    if passkey:
        page.get_by_role("button").filter(has_text="Passkey").click()
    else:
        password_login(page, "alex@localhost")
    page.wait_for_url(callback + "*")
    if passkey:
        save()
    args = urllib.parse.parse_qs(urllib.parse.urlparse(page.url).query)
    page.close()
    require(
        args.get("state") == [state] and args.get("iss") == [base + "/"],
        "wrong callback",
    )
    code = args["code"][0]
    form = {
        "client_id": client,
        "grant_type": "authorization_code",
        "resource": resource,
        "code_verifier": verifier,
        "redirect_uri": callback,
        "code": code,
    }
    if substitute:
        form["resource"] = substitute
        rejected = call("/oidc/token", form=form, expected=400)
        require("access_token" not in rejected, "substitution accepted")
        return None
    return check_token(
        call("/oidc/token", form=form),
        client,
        resource,
        cfg["key_user" if passkey else "user"],
    )


def run():
    who = call("/users/" + cfg["user"])
    require(who["id"] == cfg["user"] and who["enabled"], "person changed")
    expect = ["assistants"] if cfg["group"] else []
    if cfg["remove"] or cfg["configure"]:
        require(
            "assistants" in who["groups"], "missing expected membership before removal"
        )
        if cfg["configure"]:
            require("temporary" in who["groups"], "missing temporary membership")
        who["groups"] = expect
        call("/users/" + cfg["user"], value=who)
        who = call("/users/" + cfg["user"])
    require((who.get("groups") or []) == expect, "membership drift")
    clients = {
        "actor-login": [api, mcp],
        "kubernetes": [cluster],
        "machine": [api, mcp],
    }
    for name, resources in clients.items():
        path = "/clients/" + name
        current = call(path)
        if cfg["configure"]:
            current["allowed_resources"] = resources
            current["default_aud"] = None
            current = call(path, value=current)
        require(
            current["id"] == name
            and current["enabled"]
            and current["flows_enabled"]
            == ["client_credentials" if name == "machine" else "authorization_code"]
            and not current.get("default_aud")
            and sorted(current["allowed_resources"]) == sorted(resources),
            "changed resource mapping",
        )
    if cfg["rotate"]:
        previous = {key["kid"] for key in call("/oidc/certs")["keys"]}
        call("/oidc/rotate_jwk")
        current = {key["kid"] for key in call("/oidc/certs")["keys"]}
        require(current - previous, "issuer signing keys did not rotate")
    form = {
        "client_id": "machine",
        "client_secret": cfg["machine"],
        "grant_type": "client_credentials",
        "scope": "openid actors:read",
    }
    machine = []
    for resource in [api, mcp]:
        tokens = call("/oidc/token", form={**form, "resource": resource})
        machine.append(check_token(tokens, "machine", resource, False))
    rejected = call("/oidc/token", form={**form, "resource": cluster}, expected=400)
    require(
        rejected.get("error") == "invalid_target",
        "cluster resource not rejected as invalid_target",
    )
    result = {"machine": machine, "groups": expect}
    with sync_playwright() as pw:
        browser = pw.chromium.launch(
            args=["--ignore-certificate-errors-spki-list=" + cfg["spki"]]
        )
        try:
            if cfg["configure"] or cfg["rotate"]:
                login(browser, "actor-login", api, substitute=cluster)
                login(browser, "kubernetes", cluster, substitute=api)
            algo = call("/clients/actor-login")
            algo["access_token_alg"] = "ML-DSA-44"
            call("/clients/actor-login", value=algo)
            result["unsupported"] = login(browser, "actor-login", api)
            require(
                result["unsupported"]["alg"] == "ML-DSA-44",
                "unexpected post-quantum signature",
            )
            credentials["unsupported"] = credentials.pop("actor-login:" + api)
            unsupported = login(browser, "actor-login", mcp)
            require(unsupported["alg"] == "ML-DSA-44", "unexpected MCP signature")
            credentials["unsupported-mcp"] = credentials.pop("actor-login:" + mcp)
            algo["access_token_alg"] = "RS256"
            call("/clients/actor-login", value=algo)
            result["human"] = [
                login(browser, "actor-login", api),
                login(browser, "actor-login", mcp),
                login(browser, "kubernetes", cluster),
            ]
            result["passkey"] = login(browser, "actor-login", api, passkey=True)
        finally:
            browser.close()
    result["jwks"] = call("/oidc/certs")
    require(
        {"ML-DSA-44", "ML-DSA-65", "RS256"}.issubset(
            {key.get("alg") for key in result["jwks"]["keys"]}
        ),
        "mixed key families absent",
    )
    require(
        result["passkey"]["amr"] == ["mfa"] and not result["passkey"]["acr"],
        "review the changed passkey assurance profile",
    )
    result["credentials"] = credentials
    print(json.dumps(result))


def measure():
    method = cfg["measure"]
    elapsed = []

    def sample(callable):
        for _ in range(cfg["count"]):
            start = time.perf_counter_ns()
            result = callable()
            elapsed.append((time.perf_counter_ns() - start) // 1000)
            require(result["alg"] == "RS256", "unexpected measurement profile")

    if method == "clientCredentials":
        form = {
            "client_id": "machine",
            "client_secret": cfg["machine"],
            "grant_type": "client_credentials",
            "scope": "openid actors:read",
            "resource": api,
        }
        sample(
            lambda: check_token(call("/oidc/token", form=form), "machine", api, False)
        )
    else:
        require(method in ("passwordPkce", "passkeyPkce"), "unknown measurement")
        with sync_playwright() as pw:
            browser = pw.chromium.launch(
                args=["--ignore-certificate-errors-spki-list=" + cfg["spki"]]
            )
            try:
                sample(
                    lambda: login(
                        browser, "actor-login", api, passkey=method == "passkeyPkce"
                    )
                )
            finally:
                browser.close()
    print(json.dumps(elapsed))


if "measure" in cfg:
    measure()
else:
    run()
