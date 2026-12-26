# Identify which model setting is changing

**Add a provider** in Connection settings → Models → Add route. **Switch one Agent** in Driver → Select model. **Check actual usage** in Info → Usage. Ask for the provider, model ID, API format and endpoint only when missing. Have the user enter credentials locally. Keep model file contents and secrets private.

## Route example

Use a unique local `id`. `model` is the provider's wire ID, so two local routes may use one model. Use a provider-supported pair of `provider` and `api_type`. This example appends one route to the existing `[[models]]` list:

```toml
[[models]]
id = "deepseek-quick"
provider = "deepseek"
api_type = "chat_completions"
model = "deepseek-flash"
base_url = "https://api.deepseek.com"
api_key = "REPLACE_LOCALLY"
context_window = "1m"
thinking = "disabled"
```

For DeepSeek Chat, `thinking = "enabled"` uses `reasoning_effort = "high"` or `"max"`; disabled/default omits effort. Confirm upstream availability for the requested model. Preserve nested `provider_config`, other routes, false values and credentials. **Save models** replaces the shared document. Wait for `Model configuration saved.`

## Activate and prove

When a saved route is absent at startup, the main Assistant removes `inference.model` and starts unbound. Choose a local route in **Select model**. Other inference settings and conversation history remain intact.

1. Select the route on the target Agent. Verify **Info → Model**, **Provider / API** and **Thinking / effort**. For programmatic persistence, use `agent.config.set` with path `inference.model`, then `agent.config.get` and `agent.model.set` with `parameters` equal to `data.inference`. Check each result separately.
2. For a requested live check, confirm what will be sent and the cost, then send a short prompt. Compare Usage deltas. A tool loop can add several successful inferences; switching routes keeps the cumulative counters.
3. Save succeeded but activation failed: reread the saved choice and the running Agent. Check route ID, API format, endpoint and model name. Inspect Activity for status and request ID. Report saved, active and tested states separately, including whether verification used a live provider or a fixture.
