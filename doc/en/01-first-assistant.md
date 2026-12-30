# Chapter 1: Start Your First Assistant

[简体中文](../01-first-assistant.md)

## 1. Set up API access

We'll use DeepSeek as an example. Sign in to the [DeepSeek Platform](https://platform.deepseek.com/api_keys), create an API key, and copy it into your password manager. Make sure you have credit in your account.

**API key**: A secret key the model provider uses to identify your account and track usage. Keep it as secure as a password.

You'll need these three details later:

| Item | DeepSeek example |
| --- | --- |
| API key | `sk-0123456789abcdef0123456789abcdef` (example only; use your own key) |
| Model ID | `deepseek-flash` |
| Service URL | `https://api.deepseek.com` |

You can find the model ID and service URL in the [DeepSeek API documentation](https://api-docs.deepseek.com/).

## 2. Choose a working directory

Choose a project folder and copy its full path, such as `D:\Projects\demo` on Windows or `/home/me/demo` on Linux. This is where the assistant will work. You can also create an empty folder for your first session.

## 3. Install and start Margatroid

Open the [installation guide](install.md) and follow the instructions for your operating system. The Windows desktop app opens the workbench automatically. If you start the server from a terminal, leave it open and visit the address it displays in your browser. The default is [http://127.0.0.1:3939](http://127.0.0.1:3939).

Once you see **Connected** in the upper left, click the settings button in the upper right.

You can switch between English and Simplified Chinese under **Connection → Language** without reconnecting. This guide uses the English interface.

![Settings button in the upper-right corner of the workbench](../images/01/top.png)

## 4. Add a model

Select **Models** and click **Add route**.

- **Route id** is the name you give the model. Enter `deepseek` here.
- Set **Provider** to `deepseek` and **API type** to `chat_completions`.
- Enter the model ID, service URL, and key from step 1 in **Model name**, **Base URL**, and **API key**, respectively.

![Example DeepSeek model settings](../images/01/model.png)

Click **Save models**. When you see **Model configuration saved.**, close settings.

## 5. Create a workspace

Click the **+** next to **Workspaces** on the left.

![Plus button for creating a workspace](../images/01/create.png)

Paste the folder path you copied in step 2 into **Workspace directory** and click **Create**.

![Enter your project directory for the new workspace](../images/01/workspace.png)

## 6. Start the Assistant

Hover over the workspace you just created and click the **+** to the right of its name.

![Click the plus button in the project row to add an Agent](../images/01/add.png)

Under **Driver**, select `driver:margatroid/assistant:dev` and click **Start Agent**.

**Driver**: The program that determines how the assistant handles messages. Here you're choosing Margatroid's built-in chat assistant.

![Select and start the built-in Assistant](../images/01/agent.png)

## 7. Start a conversation

Select **assistant** on the left. Click **Select model** in the lower-right corner of the message box and choose the name you entered earlier, `deepseek`.

![Select deepseek in the message box](../images/01/select.png)

Type a message and click the blue send button. For example:

> Hi! What can you help me with?

![Send your first message](../images/01/send.png)

Once you get a reply, you're ready to go.

[Next: Get to Know Margatroid](02-overview.md)
