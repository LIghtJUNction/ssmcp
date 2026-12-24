#!/usr/bin/env python3
"""Only the disposable Manager fixture; no real accounts, decisions or push."""
from fixture import Fixture
from http.server import HTTPServer
import time

expires = 0
state = "pending"

class Notices(Fixture):
    def do_GET(self):
        global expires, state
        if self.path == "/oauth/mobile?view=notifications":
            if self.auth("fixture-owner2"):
                return self.send(200, dict(account="second",notifications=[],pending_count=0,
                                           has_more=False,in_app_enabled=False))
            if not self.auth("fixture-owner"):
                return self.send(401)
            if not expires:
                expires = int(time.time()) + 6
            return self.send(200, dict(account="atelier",notifications=[
                dict(kind="authorization",status=state,title="A resource authorization",
                     expires_at=expires,review_url="http://127.0.0.1:18777/account/actions/"+"a"*32),
                dict(kind="device_signin",status="pending",title="duplicate device",
                     expires_at=expires,review_url=None)],pending_count=1,has_more=False))
        # This test-only read marks a hypothetical completed browser action;
        # the actual Meter owner-confirmation regression uses its own HTTP fixture.
        if self.path == "/__fixture/handled":
            if not self.auth("fixture-owner"):
                return self.send(401)
            state = "handled"
            return self.send(200, {"ok":True})
        return super().do_GET()

if __name__ == "__main__":
    HTTPServer(("127.0.0.1",18777),Notices).serve_forever()
