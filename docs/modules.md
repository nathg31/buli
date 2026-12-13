# Modules

A module is a self-contained feature: its own screen, its own data, its own place in the sidebar.
It can be turned off in **Settings → Modules**, or deleted from the code. Five come with Buli:

| Id | Name | What it adds |
|---|---|---|
| `ide` | IDE | Files, search and an editor, with a chat next to the code |
| `git` | Git Tree | The commit graph, branches and worktrees |
| `issues` | Issues & feedback | Tickets, your own and those synced from Sentry. Off by default |
| `todos` | Notes | A to-do list and free notes per project |
| `services` | Services | The slot and ports of each ticket folder made by `wt.sh`, and its services started and stopped with their logs. Off by default |

`todos` is the shortest complete example. Read it before writing your own.

## How one is made

A module has two halves that share an id. Either can be missing: a screen that needs no data of
its own has no daemon half.

```
src/modules/<id>/                      the window
  index.tsx                            the manifest: name, icon, screen, shortcuts
crates/buli-daemon/src/modules/<id>/   the daemon
  mod.rs                               its methods and its share of the snapshot
```

Two lists name the modules, and nothing else does: `allModules` in `src/modules/registry.ts` and
`ALL` in `crates/buli-daemon/src/modules/mod.rs`.

## What the manifest can declare

The contract is `BuliModule`, in `src/modules/types.ts`.

| Field | What it does |
|---|---|
| `Screen`, `nav` | The screen, and its entry in the rail or in the sidebar's list, with a badge |
| `spaces` | `dev` (the default) or `all` |
| `commands` | Entries in ⌘K |
| `shortcuts` | Keys, with ⌘ |
| `SessionDetails` | Rows in a session's details |
| `provides` | Capabilities other parts of the app can call, such as "open this file in an editor" |

## What the daemon half can do

`Module` is a table of functions: `rpc`, `snapshot`, `before_session_create` (an error refuses the
session), `on_session_created` and `on_disable`. The methods a module lists are refused while it is
off. `default_on` says whether it is on until the user decides.

## Add one

A *Bookmarks* module, with a list of links per project.

**1. The table.** At the end of `MIGRATIONS` in `crates/buli-daemon/src/store.rs`:

```rust
    r#"
    CREATE TABLE bookmarks (
      id TEXT PRIMARY KEY,
      project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
      url TEXT NOT NULL,
      created_at INTEGER NOT NULL
    );
    "#,
```

**2. The daemon half.** `crates/buli-daemon/src/modules/bookmarks/mod.rs`:

```rust
//! Bookmarks: the links of a project.

use crate::api::need;
use crate::modules::{no_session_hook, nothing_to_stop, Module, RpcFuture};
use crate::util::{new_id, now_ms};
use crate::{Buli, Core};
use anyhow::{bail, Result};
use serde_json::{json, Value};

pub static MODULE: Module = Module {
    id: "bookmarks",
    name: "Bookmarks",
    default_on: true,
    methods: &["bookmark.add"],
    rpc,
    snapshot,
    before_session_create: no_session_hook,
    on_session_created: no_session_hook,
    on_disable: nothing_to_stop,
};

fn rpc<'a>(buli: &'a Core, method: &'a str, p: &'a Value) -> RpcFuture<'a> {
    Box::pin(async move {
        match method {
            "bookmark.add" => {
                let id = new_id("bmk");
                buli.store.exec("INSERT INTO bookmarks (id, project_id, url, created_at) VALUES (?, ?, ?, ?)", &[json!(id), json!(need(p, "projectId")?), json!(need(p, "url")?), json!(now_ms())])?;
                // Tells the window to fetch the snapshot again.
                buli.changed();
                Ok(json!({ "id": id }))
            }
            other => bail!("Unknown method: {other}"),
        }
    })
}

fn snapshot(buli: &Buli) -> Result<Option<Value>> {
    Ok(Some(json!(buli.store.rows("SELECT id, project_id, url FROM bookmarks ORDER BY created_at DESC", &[])?)))
}
```

Then in `crates/buli-daemon/src/modules/mod.rs`, add `pub mod bookmarks;` and put
`&bookmarks::MODULE` in `ALL`.

**3. The window half.** `src/modules/bookmarks/index.tsx`:

```tsx
import { Bookmark } from "lucide-react";
import { useState } from "react";
import { rpc } from "../../api";
import { useStore } from "../../store";
import type { BuliModule, ScreenProps } from "../types";

interface Link {
  id: string;
  projectId: string;
  url: string;
}

function Screen({ ctx, project }: ScreenProps) {
  const { act } = useStore();
  const [url, setUrl] = useState("");
  const links = ((ctx.snap.modules.bookmarks ?? []) as Link[]).filter((l) => l.projectId === project.id);
  const add = async () => {
    if (await act(rpc("bookmark.add", { projectId: project.id, url }))) setUrl("");
  };
  return (
    <section aria-label="Bookmarks" style={{ padding: 40 }}>
      <input value={url} onChange={(e) => setUrl(e.target.value)} onKeyDown={(e) => e.key === "Enter" && url.trim() && add()} placeholder="https://" aria-label="Address" />
      {links.map((l) => (
        <p key={l.id}>{l.url}</p>
      ))}
    </section>
  );
}

export const bookmarks: BuliModule = {
  id: "bookmarks",
  name: "Bookmarks",
  description: "The links of a project.",
  icon: Bookmark,
  spaces: "all",
  Screen,
  nav: { label: "Bookmarks", slot: "list" },
};
```

Then import it in `src/modules/registry.ts` and add it to `allModules`.

**4. The tests that list the modules.** Three of them spell out every id, so that a module never
appears or disappears by accident. Add yours in `src/__tests__/architecture.test.ts`,
`src/__tests__/modules.test.ts` and `crates/buli-daemon/tests/modules.rs`.

Run `pnpm typecheck && pnpm test && pnpm test:rust`, then look at it with `pnpm daemon:demo` and
`pnpm dev`.

## Remove one

Turning it off in Settings is enough to stop seeing it. To take it out of the code, delete its two
folders, its line in each list, its id in the three tests above, and its own tests. The compiler
points at what is left. `issues` has a tie elsewhere: the Sentry integration in `integrations.rs`,
which Claude also uses on its own.

Leave the tables in the migrations. Empty tables cost nothing, and an old migration must not change.
