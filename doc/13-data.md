# Chapter 13: Message Storage and Redirect-on-Write (RoW)

[简体中文](zh-CN/13-data.md)

In [Chapter 7](07-memory.md), we took a snapshot of a conversation. Even after we edited a message, restoring the snapshot brought back the original wording.

What if the conversation also contains hundreds of images? Does every snapshot put hundreds more images on disk?

Margatroid stores the images and message bodies together. A snapshot records something else: **which messages each Block referenced at the time, and in what order.**

When you change “Hello” to “Good morning”, Margatroid writes “Good morning” to a new location and points the current conversation to it. The snapshot still points to “Hello”.

**Redirect-on-Write (RoW)** means writing the modified content to a new location and then updating the reference to point there. In Margatroid, the unit of redirection is a single message.

## How does Margatroid store a message?

Take the counter from [Chapter 11](11-lua-driver.md). We’ll start with an empty test node, with page IDs starting at 1. You send “你好” (“Hello”) and the counter replies, “这是你发来的第 1 条消息。” (“This is message number 1 from you.”) Lua writes the exchange to `recent` with these two lines:

```lua
local pair = msg:user(input.content) + reply
agent:run(exc.block:append("recent", pair))
```

From Lua’s perspective, that’s one append. The storage layer writes two kinds of data.

First, it saves `input` and `reply` as separate **message pages**. Each page has its own ID, `page_id`. All the message pages for one Agent make up its **page pool**.

Second, it appends the two page IDs, in order, to the **index** for `recent`. The index records which page each position points to.

Send “再试一次” (“Try again”) and you’ll have the four pages below. For clarity, the diagram shows only the message type and body for each page.

```text
Page pool
Page ID   Type          Body
  1       user          你好
  2       assistant     这是你发来的第 1 条消息。
  3       user          再试一次
  4       assistant     这是你发来的第 2 条消息。

Index for recent
Subscript    0   1   2   3
Page ID      1   2   3   4
```

There are two numbering schemes here. **A subscript identifies a position; a page ID identifies the content.** For example, `recent[0]` looks up the first entry in the index, gets page ID 1, then reads “Hello” from the page pool.

**Message pages and SQLite pages have different units of storage.** Margatroid treats one message as one page, whereas SQLite allocates fixed-size pages on disk. A message with an image can span several SQLite pages.

## Two Blocks can share a message

Suppose we want to take the first exchange and put it in a separate Block called `excerpt`. In `listen()`, add the following code immediately after the `block:append` call above. Keep using the `checked` function from Chapter 11.

```lua
if count == 2 then
    local block = exc.block
    agent:run(block:create("excerpt"))
    local expr = msg:expression("recent[0:2]")
    local first_pair = agent:run(exc.message:eval(expr))
    agent:run(block:set("excerpt", first_pair))
end
```

Now `recent` has four messages and `excerpt` has two. How many pages do you think the pool contains?

```text
recent     [1, 2, 3, 4]
excerpt    [1, 2]

Page pool   1  2  3  4
```

Still just four. `first_pair` retains the original page references. When you pass it to `block:set`, the storage layer writes page IDs 1 and 2 directly into the index for `excerpt`.

That’s also how `history` and `compact_saved` in [Chapter 10](10-message-expressions.md) can both retain the same original text. During compaction, the Driver keeps the original messages for the chat view and selects a portion of them for the next inference call. Each Block’s index determines its own message order.

### If I send “Hello” twice, will both messages share a page?

If you type “Hello” into the chat box and send it twice in a row, each input creates a new message. The messages get separate page IDs even though the text is identical.

What matters is what you pass to the storage layer when you write:

- `block:set("excerpt", first_pair)` passes a sequence read from the same page pool, so the storage layer can reuse the page IDs.
- `msg:user(text)` constructs a new message from the body. Even if the text comes from that same message page, writing the reconstructed message creates a new page.

So when you reorder existing messages, extract part of a conversation, or group tool requests with their results, you can work directly with message sequences. Convert individual messages to Lua tables when you need to rewrite their bodies.

## What changes when you edit the first message?

After the second exchange, take a snapshot of the current Agent and name it `two`. At this point, both `recent` and `excerpt` start with “Hello”.

```text
                        recent          excerpt
Current conversation    [1, 2, 3, 4]    [1, 2]
Snapshot two            [1, 2, 3, 4]    [1, 2]
```

Now use [agent.block.edit](reference-websocket.md#agentblockedit) to change the first message in the current `recent` to “早上好” (“Good morning”). If we overwrote page 1, all four references would return “Good morning”. Even the snapshot taken before the edit would change.

Margatroid makes message pages **read-only once written**. The edit takes two steps:

1. Append page 5 to the pool to store the new `user` message, “Good morning”.
2. Change the page ID at subscript 0 in the current `recent` from 1 to 5.

```text
                        recent          excerpt
Current conversation    [5, 2, 3, 4]    [1, 2]
Snapshot two            [1, 2, 3, 4]    [1, 2]

Page 1    user    你好
Page 5    user    早上好
```

Read `recent[0]` again and you get “Good morning”. Read `excerpt[0]` and you get “Hello”. At the same subscript, 0, the two Blocks now point to different versions.

Notice something else: page 5 was the last message written, yet it appears first when you open the conversation. **The Block index determines conversation order.** Sorting by `page_id` or write time would put “Good morning” after the second exchange.

### How does this differ from copy-on-write?

Both copy-on-write (CoW) and redirect-on-write let multiple versions share existing data. The edit above illustrates the difference.

A common CoW approach is to make a private copy for the writer before modifying shared data, then edit the copy. Margatroid’s edit interface takes a complete replacement message. It appends the new version directly to the pool and updates the index. It follows the same procedure even if only one reference points to page 1.

So RoW describes **how Margatroid writes message bodies**. Creating a snapshot, on the other hand, copies the entire index database. The more snapshots you take, the more copies of the index you have.

## Why doesn’t deleting a message free up disk space?

Continuing the example, read `recent` again and call `agent.block.edit` with the latest revision, `index: 0`, and `messages: []` to delete “Good morning”. The storage layer removes the entry pointing to page 5 from the current index.

```text
                        recent          excerpt
Current conversation    [2, 3, 4]       [1, 2]
Snapshot two            [1, 2, 3, 4]    [1, 2]

Page pool               1  2  3  4  5
```

Both `excerpt` and the snapshot still use page 1. Page 5 now has zero references, but the current implementation keeps it. If you read `recent[0]` now, the assistant reply that used to come second is the first message.

Keep that in mind when editing history. `agent.block.edit` acts on a single message at the specified position. Deleting a question leaves its answer in the original Block. When tidying up an exchange with tool calls, also check that each request still matches its tool result.

**Clearing a conversation, compacting memory, and freeing disk space are three different things.** Clearing removes index entries. Compaction shortens the context for subsequent inference calls and writes a summary and a snapshot. Message bodies and media already in the pool still take up disk space.

## Where does the current conversation go when you restore a snapshot?

Pages 1 through 4 are still in the pool. To go back to the moment we took `two`, we just need to use the index from that point again.

Margatroid first renames the current index to archive it, then copies the index from `two` to serve as the new current index. Assuming `two` was the first snapshot, you’ll see three indexes after the restore:

```text
File                  recent          excerpt
@.sqlite              [1, 2, 3, 4]    [1, 2]    Current conversation
two.sqlite            [1, 2, 3, 4]    [1, 2]    Original snapshot
snapshot_2.sqlite     [2, 3, 4]       [1, 2]    Conversation archived automatically before the restore
```

`@.sqlite` represents the current timeline. Restoring `two` renames the old `@.sqlite` to `snapshot_2.sqlite`, and a copy of `two.sqlite` becomes the new `@.sqlite`.

That explains what we saw in Chapter 7: every restore adds an entry to the snapshot list. Select that entry to return to the conversation as it was just before the restore.

A snapshot covers **all Blocks belonging to one Agent**. After the restore, the last entry in `recent` points to page 4, but the pool already contains five pages. When we send another message on this node, the pool assigns it ID 6.

```text
Current recent    [1, 2, 3, 4, 6, 7]
Snapshot two      [1, 2, 3, 4]
```

Page 6 holds the new input and page 7 holds the counter’s reply. Page 5, “Good morning”, is still in the pool.

## Check the page IDs on disk

Let’s go back to the moment just after restoring `two`, before sending the next message. Here’s where Margatroid stores the normal node `/project/counter` under the default application directory:

```text
~/.margatroid/workspaces/project/agents/normal/counter/
├── state.sqlite
└── snapshots/
    ├── @.sqlite
    ├── two.sqlite
    └── snapshot_2.sqlite
```

In `state.sqlite`, the `pages` table stores message pages and `block_snapshots` keeps track of snapshots. Each file under `snapshots/` is an index database. Its `blocks` table lists Block names and their corresponding table numbers, or `inode` values.

In schema v12, `state.sqlite` stores the Agent’s JSON merge patch in `agent_config.patch`. Each time the Agent opens, Margatroid applies the patch to the Driver’s current defaults. Objects merge recursively, arrays and scalars replace the corresponding values, and `null` masks a field. Restoring a Block snapshot does not change the patch.

The Agent schema version is `PRAGMA user_version` in `state.sqlite`, currently v12. Never edit it by hand. Incompatible Agents show a sidebar warning and cannot start. For a stopped normal Agent with a supported path, choose **Upgrade and start** when starting, or **… → Upgrade database** to leave it stopped. The host keeps a copy of the database, snapshot indexes and any legacy settings under the workspace’s `backups/`, then migrates and validates a working copy before replacing the database. Protect backups as secrets. Deleting the workspace also deletes its backups. If the database is newer, update the host; downgrades are not supported.

When upgrading a v11 database, Margatroid compares the node’s old `setting.toml`, if present, with the Driver defaults and saves the field differences. The old file stays on disk but is no longer used. A compatible workspace introduction becomes an `agent_introduce` entry in `initialization.custom`. The remaining old keys appear in the `[legacy_agent_data]` configuration table. Each value is the original JSON text stored as a string, even for numbers or `null`.

To see for yourself, wait for the server to exit, copy the entire node directory, and run the following read-only queries in the copy. The table names below match the current storage format. Use the page IDs and table numbers from your own results.

First, list the Blocks in the current index:

```bash
sqlite3 -readonly snapshots/@.sqlite 'SELECT name, inode FROM blocks ORDER BY inode;'
```

If the `inode` for `recent` is 3, its index table is `block_3`. Sort the entries by `position` to compare the current conversation with the one from before the restore:

```bash
sqlite3 -readonly snapshots/@.sqlite 'SELECT page_id FROM block_3 ORDER BY position;'
sqlite3 -readonly snapshots/snapshot_2.sqlite 'SELECT page_id FROM block_3 ORDER BY position;'
```

`position` is the database sort key. Deleting an entry can leave gaps between keys. Message expressions number the rows in the query result from 0, without gaps.

Now look at the two versions in the page pool:

```bash
sqlite3 -readonly state.sqlite 'SELECT page_id, content FROM pages WHERE page_id IN (1, 5);'
```

```text
1|你好
5|早上好
```

A page ID only has meaning within its own pool. When backing up `two.sqlite`, save the corresponding `state.sqlite` with it. To preserve workspace registrations, node settings, and Driver resources for the whole application, wait for the server to shut down completely and copy all of `MARGATROID_HOME`. Back up project files separately from their respective project directories.

## How can you use this when writing a Driver?

- **Reuse original messages.** Pass the sequence returned by evaluating an expression directly to `block:append` or `block:set`. Blocks can share references within the same page pool.
- **Edit one message.** Use `agent.block.read` to get the full array and `revision`, then pass the subscript and revision from that same read to `agent.block.edit`. If there’s a revision conflict, read again and check which row you want to edit.
- **Estimate the cost of an edit.** Replacing one message adds just one message page, but the server first reads the entire Block to check the revision. The longer the conversation, the more data that check reads.
- **Handle write errors.** Message pages and indexes commit separately. Even if the pool write succeeds, the index commit can fail. If you get `CommitUnknown`, reread the target Block to see which messages are already in the conversation before deciding whether to retry.

To follow the implementation, start with [how Execution reuses page references](../crates/margatroid/execution/plugin/src/data.rs), then look at [single-message edits](../crates/margatroid/storage/core/src/blocks.rs), [the page pool and indexes](../crates/margatroid/storage/core/src/page_store.rs), and [snapshot restoration](../crates/margatroid/storage/core/src/blocks/snapshots.rs).

---

[Previous: The WebSocket API and Custom UIs](12-driver-ui.md) · [Contents](README.md) · [Storage API Reference](../crates/margatroid/storage/core/src/lib.rs) · [Next: Architecture Overview](14-architecture.md)
