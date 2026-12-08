# Product claims and evidence

Reviewed against SSMCP `main` commit [`5a4cc2954b8b11850346fe1f4784f8466a958394`](https://github.com/LIghtJUNction/ssmcp/commit/5a4cc2954b8b11850346fe1f4784f8466a958394) on 2026-12-08. The film presents the product behavior documented in this revision.

| Film statement | Evidence | Scope |
| --- | --- | --- |
| MCP services, commands, files and reusable skills | [Configuration reference](https://github.com/LIghtJUNction/ssmcp/blob/5a4cc2954b8b11850346fe1f4784f8466a958394/README.md#configuration-reference) documents MCP resources, CLI mounts, file/directory mounts and `$`/`$$` skill mounts. | Resources must be explicitly configured and accessible to the publisher. |
| Resources organized by paths | [Meta MCP browsing](https://github.com/LIghtJUNction/ssmcp/blob/5a4cc2954b8b11850346fe1f4784f8466a958394/README.md#browse-mounts-with-meta-mcp) documents hierarchical mounts, discovery, selection and direct calls. | The layered scene illustrates resource flow through the gateway. |
| One connection between AI clients and local resources | [Project introduction](https://github.com/LIghtJUNction/ssmcp/blob/5a4cc2954b8b11850346fe1f4784f8466a958394/README.md) describes the publisher and receiving server; the root MCP endpoint exposes mounted resources. | Clients require the relevant MCP transport and authorization support. |
| Mount, route and authorize | [Authorize publishing](https://github.com/LIghtJUNction/ssmcp/blob/5a4cc2954b8b11850346fe1f4784f8466a958394/README.md#authorize-publishing) and the configuration reference document these steps. | Authorization is configured per deployment. |
| Self-hosted | [Run the server](https://github.com/LIghtJUNction/ssmcp/blob/5a4cc2954b8b11850346fe1f4784f8466a958394/README.md#run-the-server) and LAN deployment document operating one's own receiving host. | The operator is responsible for deployment and host access. |
| Read-only resources, sharing and human approval | [Users, resource permissions and human actions](https://github.com/LIghtJUNction/ssmcp/blob/5a4cc2954b8b11850346fe1f4784f8466a958394/docs/access.md) and the README introduction describe per-mount read-only options, hosted resource sharing, locks and same-site confirmation links. | Read-only behavior is configured per mount; sharing and human confirmation follow the deployment’s access controls. |
| SSMCP + p2mcp; `p2mcp wrap codex` | [Connect an external AI to Codex or Claude Code](https://github.com/LIghtJUNction/ssmcp/blob/5a4cc2954b8b11850346fe1f4784f8466a958394/README.md#connect-an-external-ai-to-codex-or-claude-code) documents the local p2mcp listener, SSMCP mount and exact launch command. | p2mcp provides the local Codex harness; SSMCP exposes its MCP endpoint to remote clients. |
| Open source | [MIT license](https://github.com/LIghtJUNction/ssmcp/blob/5a4cc2954b8b11850346fe1f4784f8466a958394/LICENSE). | The software uses MIT; system fonts retain their own licenses. |
| 安全私有的 MCP 服务器聚合网关 | The [project paper title](https://github.com/LIghtJUNction/ssmcp/blob/5a4cc2954b8b11850346fe1f4784f8466a958394/README.md#open-source-paper), [server identity checks](https://github.com/LIghtJUNction/ssmcp/blob/5a4cc2954b8b11850346fe1f4784f8466a958394/README.md#server-identity), access controls and self-hosting support this product description. | The receiver terminates TLS; mounted commands run with the publisher’s operating-system privileges. |

## Editorial review

The narrative moves from the user's tools to their organization, the gateway's role, deployment and access controls, and then a concrete p2mcp workflow. Each shot has one main message. English supports the Chinese primary copy. The product and companion-project names are consistent, and claims are limited to documented behavior.

Review sharp frames for legibility and play the complete compressed video at normal speed to assess motion continuity and reading time.
