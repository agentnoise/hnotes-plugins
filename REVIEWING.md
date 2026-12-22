# Reviewing a plugin

The sandbox limits what a plugin can do; the review decides whether it should do it. Approve only what you've read. If something isn't clear, ask the author in the pull request.

Start from the check's summary (the run's "Summary" page): permissions, host functions used, warnings, and the zip's sha256.

## Every submission

- [ ] **The checks passed**, and every warning is either fixed or explained in the pull request. "Asks for X but never calls …" means the permission should be dropped.
- [ ] **Read the whole diff**: `manifest.json`, `server/src/`, `views/`, `Cargo.toml`. For an update, read what changed since the published version.
- [ ] **Dependencies**: any crate added or bumped in `Cargo.toml` / `Cargo.lock` is a well-known crate with that exact name (watch for look-alike names), and is needed.
- [ ] **Permissions match the purpose** described in the README, and the README says why each is needed.
- [ ] **Name, id and description** are honest and don't pass the plugin off as someone else's or as part of hnotes.
- [ ] **Version and `min_host`**: raised for any change; `min_host` passes the check.

## By permission

- **`http_fetch`**: which addresses does it call? They should come from the user's settings or be the service the plugin is for. Nothing is sent anywhere the README doesn't mention (no analytics or tracking calls). Note contents only go out when the user asked for that.
- **`local_http_fetch`**: only for devices on the user's network (a printer, a home server), with the address in the settings.
- **`write_notes` / `write_files`**: what does it write, and where? It shouldn't overwrite notes the user didn't point it at.
- **`write_databases`**: which databases, and does it create them only when asked?
- **`use_ai`**: what text is sent to the AI, and is it what the user expects?
- **`subscribe_events`**: what does it do on each change? It must stay cheap: events come with every save.
- **Secrets**: API keys and tokens are settings with `"secret": true`, and the code never logs them or puts them in notes.

## Views

Views run in a frame with no network and no access to hnotes; they can only call the plugin's own endpoints.

- [ ] The code is readable. Minified or obfuscated code is acceptable only with its source in `views/` and a way to rebuild it.
- [ ] What a view sends through `call` matches what its endpoint expects.

## Optional: rebuild it yourself

```sh
python3 tools/registry.py build plugins/<id> --out /tmp/check
```

The sha256 it prints must equal the one in the check's summary.
