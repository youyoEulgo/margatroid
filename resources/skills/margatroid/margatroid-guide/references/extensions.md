# Skill packages and MCP connections

## Extend one Agent

Choose a Skill for instructions and supporting files, MCP for callable services. Confirm the intended Agent, trusted source and authority to change startup settings. For a usage question supply the matching example directly.

### Register a Skill

1. Keep the whole directory together. The entry is `<name>/SKILL.md` with YAML `name` matching the directory and a concrete `description`. Bundled packages live in `$MARGATROID_HOME/skills/margatroid/`, usually `~/.margatroid/skills/margatroid/`. Use an accessible absolute path with the home directory expanded, or a path relative to the Agent's project root.
2. Call `skill_register` with `{"path":"margatroid-guide/SKILL.md"}`. Check `alias`, `skill_md` and `files`. A successful registration creates a reader for that Agent. Installation only places files on disk.
3. Use the **returned alias** with `{}` for the entry or `{"path":"references/driver.md"}` for a listed file. When the schema already lists the needed reference, read it directly. Treat resource text as task guidance within the user's scope.
4. The built-in Assistant replays `initialization.custom` on restart. If persistence fails, check for the session alias and inspect that array. Keep the source path stable. Restart the Agent to rebuild a saved inventory after adding files.

### Connect MCP

Use `mcp_register` with the user's actual endpoint. Example for a running local HTTP service:

```json
{"alias_prefix":"time_","server":{"transport":"http","url":"http://127.0.0.1:8307/mcp"}}
```

For stdio use `server:{transport:"stdio",command:string,args?:string[],env?:Record<string,string>}`. Review the program and arguments with the user before launch. HTTP accepts optional `headers`. Saved arguments in `initialization.custom` travel with `.mga` exports and run automatically at Assistant startup. Only import trusted packages. Protect credentials and redact diagnostics. Editing the array replaces it as a whole; preserve unrelated entries.

Use a distinct prefix per service (default `mcp_`). Check returned `aliases`, keep the owner `task_id` running, and test one permitted read. `<prefix>update` replaces the connection and startup entry with complete new parameters, including the desired prefix. Report session availability, saved startup state and observed restart behavior separately.

## Margatroid Skill package contract

A Skill is a directory. The registration tool validates its entry, inventories files recursively and registers a static tool backed by the same Lua script. The model gets the alias, description and input schema. Body text is retrieved on demand.

### Minimal package

```text
release-notes/
  SKILL.md
  references/format.md
```

`SKILL.md`:

```markdown
---
name: release-notes
description: Draft release notes from a reviewed diff. For the exact output template pass path references/format.md.
---

Group user-visible changes by feature, fix and migration. Cite the supplied commits.
Return a draft and flag claims that need evidence. Publish only on explicit request.
```

`references/format.md`:

```markdown
## Release template
Version and date, then Features, Fixes and Migration. Each item names the user action, outcome and source commit.
```

Register with `skill_register({"path":"release-notes/SKILL.md"})`. The resulting tool is named `release-notes`. Use `{}` for the entry or `{"path":"references/format.md"}` for the template. These are alternative first calls. The `path` enum contains exact case-sensitive, slash-separated package paths. For a specific question pick a matching path immediately. Markdown anchors serve human navigation; pass the file path alone to the reader.

### Validation and dispatch

- Entry: UTF-8 text, optional BOM. YAML mapping between standalone `---` lines starting on line one. Required `name` matches the canonical directory basename, 1–64 characters, lowercase ASCII letters, digits and single internal hyphens. `description` is a meaningful string of 1–1024 Unicode characters. Quote YAML scalars containing a colon followed by whitespace.
- Optional keys: `license`, `compatibility` (1–500 characters), `allowed-tools` (string), `metadata` (string-to-string map). Registration uses `name` and `description` for the exposed tool. Runtime permissions come from actual tools and wrappers.
- Entry and file reads: at most 8 MiB each. Contents stay within the canonical root. Use ordinary files and directories. Inventory counts files and directories together, up to 10,000 entries. Installer resource copies require regular files and directories. Keep paths stable and include every referenced resource in the package.
- `binding == nil` selects registration. Registered calls carry `{kind,skill_md,files}` in `binding`. The host supplies it. The only public reader argument is optional `path`. Exactly one file is returned per call. Paths with `.` or `..` components, absolute paths and entries outside the recorded inventory fail validation.
- UTF-8 files return text, including script source. NUL bytes or invalid UTF-8 produce metadata `{path,relative_path,kind:"binary",size_bytes}`. Use text examples for code and avoid secrets anywhere under the root.
- Registration stores the canonical entry path and registration alias in `initialization.custom`. The built-in Assistant runs the array on startup. A custom Driver implements its own replay. A save failure may leave a session-only tool. Check active aliases first. A fresh read sees edits to inventoried text; a fresh registration refreshes metadata and inventory. For a persisted alias, restart after confirming active work can stop.

### Optimize reads

Write the trigger, expected deliverable and useful direct paths in `description`. Put the smallest working solution, input assumptions and acceptance check in `SKILL.md`. Use one self-contained file per larger task; a reader only needs the chosen file. Keep the path list short because every active alias exposes it to the model. For verification, register a clean copy, compare the generated enum with the package, read every listed path, then verify startup replay.
