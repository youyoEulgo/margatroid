# Chapter 2: Get to Know Margatroid

[简体中文](../02-overview.md)

In the last chapter, you said hello to the Assistant. Now ask it to read a file and see how it finds the answer.

## 1. See who you're talking to

Open the workbench. On the left, select the `assistant` you created in the last chapter.

![The workbench shows assistant selected under project on the left and the previous conversation on the right](../images/02/conversation.png)

On the left, `project` is your workspace. It corresponds to the project folder you chose. The `assistant` listed under it is the Agent you just talked to.

**Agent**: An assistant that runs independently in a workspace, with its own address, settings, and conversation history.

Click **Info** at the top to see the assistant's details.

![Info shows the Agent's address, workspace, current model, and total model calls](../images/02/info.png)

- **`/project/assistant`** is the assistant's address in Margatroid. A workspace can have multiple assistants.
- **Model** shows the selected model. In the screenshot, `deepseek` is the **Route id** you entered in the last chapter.
- **Usage → Inferences** shows how many times this assistant has called the model. Note the number you see. In the screenshot, it's **1**.

## 2. Ask the Assistant to read a file

In your workspace folder, create a plain text file named `note.txt`. Write anything you like and save it.

Example: note.txt
> Margatroid

Normally, you can just ask, “What's in `note.txt`?” The model chooses a tool based on your question.

This time, include the tool name so you can match it to the tool call in the conversation. Return to the workbench, click **Driver** at the top, and send:

> Please use read_file to read note.txt and tell me what it says.

Whatever the tool reads will go to your chosen model provider, so the single line above is enough for this exercise.

![1 tool call appears between the question and the answer](../images/02/tool-call.png)

## 3. Trace the answer to its source

Click **1 tool call** above the answer, then click **read_file**.

![Expanded read_file call showing the file path in the first field and the first line of text in the second](../images/02/tool-result.png)

`path` names the file the model asked to read. Below it, `1` is the line number and “Margatroid” is the exact text the tool read from the file. Compare it with what you saved.

The **model** decides which tool to call. The **tool** performs the operation on your computer. The **Driver** coordinates the steps: sending your question to the model, running the tool calls it requests, and returning the results to the model. In the last chapter, you chose the built-in Assistant Driver.

## 4. Why did one question take two model calls?

Click **Info** again and check **Usage → Inferences**. In the screenshot, the count went from **1** to **3**.

On the first call, the model received your question and asked to read `note.txt`. On the second, it received the file contents and answered, “The file says Margatroid.”

![Inferences shows 3 after the file was read](../images/02/usage.png)

That turn took **one tool call** and **two model calls**.

**Turn**: Everything that happens from the moment the assistant receives your question until it finishes answering.

Your assistant might list the directory before reading the file. You can expand each step in the conversation.

Return to **Driver** and try a follow-up:

> Write a one-sentence introduction to this project.

![The Assistant uses the project name Margatroid from the previous turn in its introduction](../images/02/follow-up.png)

The file contents from the previous turn are already in conversation memory, so the model can use them right away.

---

[Previous: Start Your First Assistant](01-first-assistant.md) · [Contents](../README.md) · [Next: Server Configuration and Access Control](03-server.md)
