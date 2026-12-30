# Chapter 7: Memory and Snapshots

[简体中文](../07-memory.md)

Want to try a different wording without losing your place in the discussion? Take a snapshot of the assistant's memory first. Let's try it with Chinese and English titles for a README.

**Snapshot**: A copy of all the assistant's conversation memory at a particular moment. You can restore it later and pick up where you left off.

## 1. View recent messages

Select `assistant` and send:

> Suggest a Chinese title for Margatroid's README.

Once you get a reply, click **Advanced** below the message box.

![Advanced button below the message box](../images/07/advanced.png)

Select **Context**. The `recent` entry at the top is where the built-in Assistant stores recent messages. Click a message in the list on the left to see its full contents on the right.

![The selected assistant reply in Context reads Margatroid 使用指南](../images/07/context.png)

The screenshot shows two messages: `user` is your question, and `assistant` is the suggested title, “Margatroid 使用指南” (Margatroid User Guide). If you're continuing the conversation from earlier chapters, look near the bottom of the list for these two messages.

## 2. Save the version with the Chinese title

Switch to **Snapshots**, enter `readme` in **Snapshot name (optional)**, and click **Create snapshot**.

![Name the snapshot readme and click Snapshot](../images/07/save.png)

The message `Snapshot created for all Blocks.` confirms the save. Note the number next to `readme.sqlite`. In the screenshot, it's **Snapshot 1**.

**Block**: An ordered collection of messages. In the confirmation, `all Blocks` includes recent messages, history, and summaries.

## 3. Try an English title, then go back to the Chinese version

Close **Advanced** and send:

> Translate this title into English.

![The conversation shows the Chinese title followed by the English title](../images/07/english.png)

Now suppose you want to keep writing from the Chinese title. Wait for the assistant to finish its current task, open **Advanced → Snapshots**, find `readme.sqlite`, and click **Restore** on the right of that row.

![Find the Restore button next to readme.sqlite](../images/07/created.png)

The confirmation dialog shows the snapshot number. **Restoring affects all of this assistant's message Blocks.** Project files, assistant settings, and cumulative model usage stay as they are. Running tasks continue. If the assistant already wrote the English title to `README.md`, the file on disk still has the English version.

Check the number and confirm. When you see `All Blocks restored.`, close the panel. The last reply is the Chinese title again.

![After restoration, the conversation ends with the Chinese title](../images/07/chinese.png)

**Where did the English version go?** Just before restoring, Margatroid saves the current conversation as a separate snapshot. In the screenshot, the new **Snapshot 2** contains the English title. Restore it to continue discussing the English version.

![The snapshot list contains readme.sqlite and snapshot_2.sqlite, saved automatically before the restore](../images/07/restored.png)

## 4. How do you compact a long conversation?

A snapshot lets you return to a point in time. Compaction lets the assistant keep working with a summary of earlier discussions and the full text of recent messages.

By default, the built-in Assistant compacts automatically when context usage reaches **80%** and there are earlier messages to compact. You can also click the **+** in the lower left of the message box and choose **Compact context**.

<img src="../images/07/menu.png" width="375" alt="Compact context in the message box's plus menu">

Compaction calls the model to generate a summary. Once the summary is ready, the assistant saves a snapshot before reorganizing its memory. Click **Compact** in the conversation to read the summary.

<img src="../images/07/compacted.png" width="380" alt="Expandable Compact summary at the end of the conversation">

If you see `No earlier context to compact`, the conversation is still short. By default, the assistant keeps the last 16 user and assistant messages and their associated tool results. Once the conversation grows longer, there will be earlier messages to compact.

## 5. Why can you still scroll back to the original messages?

Open **Advanced → Context**, replace `recent` in **Message expression** with the line below, click **Evaluate**, and select the first message on the left.

```text
history + compact + recent
```

Together, `history`, `compact`, and `recent` make up the history displayed in the conversation. The first message is still “Suggest a Chinese title for Margatroid's README.”

![The displayed history starts with the original request for a Chinese title](../images/07/history.png)

Try again with this expression:

```text
compact + compact_saved + recent
```

This is the conversation memory the assistant sends to the model. The summary now comes first, followed by the original messages preserved in `compact_saved` and any messages added since compaction.

![The model's memory starts with a summary of the README discussion](../images/07/input.png)

To check the exact wording of an earlier message, scroll back through the conversation. To see what the assistant will refer to next, look at the result of the second expression.

---

[Previous: Tools and Execution Permissions](06-tools.md) · [Contents](../README.md) · [Next: Multi-Agent Collaboration](08-collaboration.md)
