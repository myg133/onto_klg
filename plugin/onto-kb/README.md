# onto-kb plugin

Skill + stdio MCP server for the local ontology knowledge base.

The CLI and MCP server are the same binary: `onto` (subcommand `onto mcp`). No separate MCP executable.

## Install / update

The target environment must receive the whole plugin directory, not only `SKILL.md`:

```text
plugin.json
mcp.json
skills/onto-kb/
bin/onto-mcp.cmd
```

A copied skill alone does not register the MCP server.

1. Build/install `onto`; the wrapper finds `%USERPROFILE%\.onto\bin\onto.exe`, `ONTO_BIN`, or `onto` on PATH.
2. Install/update the marketplace plugin:

```bash
omp plugin marketplace add /path/to/onto_klg
omp plugin install onto-kb@onto-local --scope project --force
```

3. Restart the OMP session/daemon so the MCP config is reloaded.
4. Verify the session exposes `onto_*` tools (for example `onto_doctor`).

The agent gets:
- `skills/onto-kb/SKILL.md`
- `onto_*` MCP tools over stdio

## MCP

`mcp.json` uses the portable `${PLUGIN_ROOT}` launcher:

```json
{"command":"${PLUGIN_ROOT}/bin/onto-mcp.cmd","args":[]}
```

The launcher invokes the existing `onto mcp` binary; there is no separate MCP executable. It resolves the library from the project cwd (`.onto`) or `ONTO_HOME`.
