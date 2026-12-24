#!/usr/bin/env python3
"""Disposable trusted HTTPS Manager fixture; no actual accounts or approvals."""
from fixture import Fixture, pending
from http.server import ThreadingHTTPServer
import ssl, sys, time

expires = 0
state = "pending"
slow = True
duplicate = "b"*32
review = "a"*32
origin = "https://127.0.0.1:18777"

class Notices(Fixture):
    def do_GET(self):
        global expires, state, slow
        if self.path == "/oauth/mobile":
            if self.auth("fixture-owner"):
                # Exact same tap-allowed resource action also appears below.
                # Keep this separate native review intact.
                pending[duplicate] = dict(id=duplicate,mode="tap",title="Native resource review",
                    detail="Fixture owner confirmation",expires_at=int(time.time())+900)
            return super().do_GET()
        if self.path == "/oauth/mobile?view=notifications":
            if self.auth("fixture-owner2"):
                return self.send(200, dict(account="second",notifications=[],pending_count=0,
                                           has_more=False,in_app_enabled=False))
            if not self.auth("fixture-owner"):
                return self.send(401)
            if slow:
                slow=False
                time.sleep(2.5)
                return self.send(503)
            if not expires:
                expires = int(time.time()) + 25
            return self.send(200, dict(account="atelier",notifications=[
                dict(kind="authorization",status=state,title="A resource authorization",
                     expires_at=expires,review_url=origin+"/account/actions/"+review),
                dict(kind="authorization",status="pending",title="Duplicate resource review",
                     expires_at=int(time.time())+900,review_url=origin+"/account/actions/"+duplicate),
                dict(kind="device_signin",status="pending",title="duplicate device",
                     expires_at=expires,review_url=None)],pending_count=2,has_more=False))
        if self.path == "/__fixture/handled":
            if not self.auth("fixture-owner"):
                return self.send(401)
            state = "handled"
            return self.send(200, {"ok":True})
        return super().do_GET()

if __name__ == "__main__":
    server=ThreadingHTTPServer(("127.0.0.1",18777),Notices)
    context=ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(sys.argv[1],sys.argv[2])
    server.socket=context.wrap_socket(server.socket,server_side=True)
    server.serve_forever()
