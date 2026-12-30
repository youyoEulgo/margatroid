# Chapter 5: Models and Inference

[简体中文](../05-models.md)

In Chapter 1, you gave `deepseek-flash` the name `deepseek`. Now use the same model and API key to add a second option, `deepseek-quick`, with thinking turned off. You can switch to it for tasks like translating text or revising titles.

## 1. Find the model settings

Click the settings button in the upper right of the workbench and select **Models**. Scroll past the first configuration and click **Add route**.

**Route**: A set of model settings you can select in the message box. You can have several routes for the same model.

If you switch computers or delete a route, the saved route may no longer be available locally. In that case, the built-in assistant clears the model selection at startup but keeps inference settings such as temperature. When you see **Select model**, choose an available local route to continue the conversation.

![Click Add route in the lower left](../images/05/first.png)

## 2. Add a route with thinking turned off

Fill in **Route 2** as follows. **Route id** is the name you see in the menu. **Model name** is the model ID supplied by the provider.

| Field | Value |
| --- | --- |
| Route id | `deepseek-quick` |
| Model name | `deepseek-flash` |
| Provider | `deepseek` |
| API type | `chat_completions` |
| Base URL | `https://api.deepseek.com` |
| API key | Paste the key you used in Chapter 1 from your password manager. |
| Context window | `1m` |
| Thinking | `disabled` |
| Reasoning effort | `Default` |

**Context window**: The maximum amount of content a model can process at once. `1m` means one million tokens.

![New deepseek-quick route with Thinking set to disabled](../images/05/saved.png)

Click **Save models** and close settings once you see the confirmation.

**Save models** saves the model list shared by all assistants on this server. Next, select the new configuration for `assistant`.

## 3. Switch routes for the current assistant

Select `assistant` and return to **Driver**. Click `deepseek` in the lower right of the message box and choose `deepseek-quick`.

![The model menu lists both deepseek and deepseek-quick](../images/05/choose.png)

Open **Info** to check the current model:

![Info shows deepseek-quick as the current model with Thinking disabled](../images/05/info.png)

**Model** shows `deepseek-quick`, and **Thinking / effort** shows `disabled · —`. Other assistants keep their own selections.

## 4. Send a message

Return to **Driver** and send:

> Translate “安装并启动 Margatroid” into English.

![Example translation: Install and run Margatroid.](../images/05/answer.png)

Open **Info → Usage** to see this assistant's cumulative usage. The totals keep growing even when you switch models.

- **Inferences**: The number of successful model calls.
- **Input tokens**: How much content you sent to the model.
- **Output tokens**: How much content the model generated.

**Token**: A small unit of text a model processes, such as a single character or part of a word.

![Example usage totals: one inference, 6,745 input tokens, and 25 output tokens](../images/05/usage.png)

## 5. Switch back to deepseek

Click `deepseek-quick` in the lower right of the message box, choose `deepseek` again, and ask:

> Turn that English translation into a subheading for a README.

The assistant continues the same conversation. In Chapter 1, you left **Thinking** at `Default`, so the provider chooses the default mode.

To turn thinking on explicitly, set **Thinking** to `enabled` in the first configuration, set **Reasoning effort** to `high` or `max`, and click **Save models**.

Reference: [DeepSeek Thinking Mode](https://api-docs.deepseek.com/zh-cn/guides/thinking_mode/).

---

[Previous: Manage Workspaces and Agents](04-workspace.md) · [Contents](../README.md) · [Next: Tools and Execution Permissions](06-tools.md)
