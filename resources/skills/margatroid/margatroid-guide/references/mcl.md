# MCL and AgentMessage — read, run, store

MCL text describes a read. `agent.evaluate` accepts `{address,expression}` on a registered socket and returns `data: AgentMessage[]` on success. A useful first request:

```json
{"type":"agent.evaluate","id":"view-1","message":{"address":"/project/assistant","expression":"(history + compact + recent)[len-50:len]"}}
```

Return the expression first, then name its input Blocks, ordering and empty-case result.

| Goal | Expression |
| --- | --- |
| Last row, empty allowed | `recent[len-1:len]` |
| Last row, require one | `recent[len-1]` |
| Last two rows of a paired counter | `recent[len-2:len]` |
| Latest Assistant page | `(history + compact + recent)[len-50:len]` |
| Previous page | `(history + compact + recent)[len-100:len-50]` |
| Default model input | `@message:margatroid/assistant-soul:dev + compact + compact_saved + recent` |

## Grammar and boundary cases

```text
expression = term { "+" term }
term       = primary { "[" position [ ":" position ] "]" }
primary    = "[]" | block | resource | "(" expression ")"
position   = uint | "len" [ ("+" | "-") uint ]
block      = [A-Za-z_][A-Za-z0-9_-]*
resource   = "@message:" scope "/" name ":" tag
uint       = [0-9]+
```

Quoted delimiters are literal. Braces repeat, unquoted brackets mark optional parts; block and uint use regex notation. Supply three explicit resource segments e.g. `@message:margatroid/assistant-soul:dev`. Use ordinary segment names; whitespace, control characters, separators, single/double dot segments and expression delimiters produce parse errors. In a slice both endpoints are mandatory. Bare negative positions, open slices, steps and chained arithmetic are syntax errors. `len` resolves at each selection against its left operand.

For `a=[A,B,C,D]` and an existing empty `b`:

- `a[0] + a[0]` → A,A. Selection binds tighter than concatenation. Order and repeated positions survive source deduplication.
- `a[len-1]` → D as a sequence. `a[len]`, `a[len+1]` and `b[0]` fail with index out of bounds.
- `a[len-3:len-1]` → B,C. `a[1:3][len-1]` → C. `a[len-6:len+1]` → A,B,C,D. `a[3:1]`, `b[len-1:len]` and `[]` → empty sequence. Endpoints clamp to [0,length]; end is exclusive.
- `(history + compact + recent)[len-100:len-50]` selects the preceding Assistant page. Refresh the whole visible window when `agent.block.sync` arrives during pagination. For inference use configured soul plus `compact + compact_saved + recent`. `history` contains archived originals, including the retained suffix.

## Wire records

Common fields: `type`; optional `tag` and `extension` objects, optional nullable `created_at_ms` assigned on page write. Preserve extensions as opaque values. Order follows the array. Stream and log `sequence` belong to their envelopes. `Media = {media_type:string,data:base64String}`. Examples of one matched group:

```json
[
  {"type":"system","content":"Answer briefly."},
  {"type":"user","content":"Read note.txt","data":[]},
  {"type":"assistant","tool_calls":[{"id":"c1","tool_name":"read_file","arguments":"{\"path\":\"note.txt\"}"}],"stop_reason":"tool_calls"},
  {"type":"tool_call","tool_call_id":"c1","tool_name":"read_file","content":"Margatroid","failed":false,"data":[]},
  {"type":"assistant","content":"Margatroid","tool_calls":[],"stop_reason":"completed"}
]
```

`content` is required for system, user and tool_call. `data` is optional on user/tool_call. A saved assistant needs visible text or valid calls. Optional fields: `request_id`, `reasoning`, `usage`, `stop_reason` (`completed`, `tool_calls`, `length`, `content_filter`). `usage` carries `input_tokens`, `output_tokens`, nullable `cache_hit_tokens`. At most 256 calls per row; distinct visible IDs ≤256 bytes and tool names ≤64 bytes. `arguments` encodes a JSON object as a string. Match results by ID within the group and preserve every result, including `failed:true`.

## Lua signatures

Use `local m = margatroid` inside a Driver after Agent creation.

- `m.mcl:expression(text) → Expression`. Syntax errors raise at construction. `expr:eval() → Result<MessageSequence>`. Re-evaluation reads current sources; previous results keep their selected page references. Storage must remain open for deferred reads.
- `m.message:from_table(rows) → MessageSequence`. Rows form a dense one-based Lua array. A single message needs two table levels: `{{type="user",content="Hello"}}`.
- `a+b` combines two expressions or two sequences bound to one target. Both support `[i]` and `:slice(start,finish)` with zero-based indices. The Lua method takes two explicit integer or nil arguments; nil selects the corresponding edge. Use the MCL grammar above in text expressions.
- `seq:len()` and `seq:empty()` inspect the sequence structure. `seq:kind()`, `:content()`, `:tag()` require exactly one row. `:usage()` and `:stop_reason()` require one assistant. Missing optional fields yield nil. `:has_data()`, `:has_reasoning()`, `:has_tool_calls()` inspect the entire sequence. Property errors raise Lua errors.
- `seq:to_table():unwrap()` exports a separate array indexed from 1. Use `seq` directly for same-Agent Block reuse. Reconstructing from the table creates fresh messages.
- `m.mcl:effect("inference", {turn=turn,tag={...}})` or `m.mcl:effect("toolcall", {turn=turn})`. Options are optional. Omitted turn runs independently. `seq:run(effect)` performs work each time. `first >> next` composes up to 256 steps, returning the last step's output. Preserve intermediate calls explicitly for storage.

```lua
local function step(input, turn)
    local m = margatroid
    local reply, err = input:run(m.mcl:effect("inference", {turn=turn})):unwrap()
    if err then return nil, err end
    if reply:has_tool_calls() then
        local results, failure = reply:run(m.mcl:effect("toolcall", {turn=turn})):unwrap()
        if failure then return nil, failure end
        return reply + results, nil
    end
    return reply, nil
end
```

Caller owns turn cleanup and Block writes. `toolcall` takes one assistant and returns ordered results or an empty sequence for zero calls. Check each `failed` flag separately from `run` failure. Each `Result:unwrap()` yields `value,nil` or `nil,err`. Error fields: `stage`, `kind`, `message`, `retryable`, optional `step` (one-based), `details`, `request_id`. Examples: `eval`/`InvalidRange`, `to_table`/`MaterializationFailed`. A retry hint concerns that step; inspect effects before replaying writes.

## Limits

16 KiB expression, depth 64, 1,024 nodes. Count each distinct source before slicing: 65,536 rows total. Each logical operation is limited to 65,536 items, cumulative work to 16 times that. Read and slice charge input length, concat output length, index one. Loaded inputs share 64 MiB at evaluation; each materialization/export has its own 64 MiB budget. A missing source fails even when the final slice would skip it.
