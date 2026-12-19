# Real Windows CLI ↔ Meter compatibility

The **Windows Meter OAuth compatibility** Actions workflow runs when relevant
files change on main, weekly, or manually. It cannot release or deploy. The
Windows job uses the SSMCP source under test and the pinned public Meter source
from the same run. WSL2 is confined to the disposable hosted runner and its
ordinary OAuth service binds only to loopback. All private signing material and
state are created afresh in the fixture. The one-day artifact contains only a
test build of public Meter source, its digest, and its source revision.

What a green run proves:

- Native Windows CLI completed real pinned-TLS ordinary publisher device login.
- The same CLI cannot reuse that publisher approval for consumer access using
  device code. Meter denied that operation; it neither redeemed a token nor
  changed the client credential cache.
- The independent Linux server test used real Meter handlers for browser PKCE,
  identity, and explicit consent, including denial and replay handling.

What it does not prove: native Windows browser handoff, GUI login, authorized
remote terminal invocation, production relay behavior, or server rollout. Do
not enable ordinary `mcp` with a publisher device grant to make a test green.
A separate owner-terminal lane will need reviewed matching client/server source
and its own positive and negative consent cases. Do not reuse production keys
or a deployment service to run either lane.
