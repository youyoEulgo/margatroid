# Chapter 4: Manage Workspaces and Agents

[简体中文](zh-CN/04-workspace.md)

Suppose you're writing documentation for `project` and want to keep that conversation separate from everyday discussions. Create another assistant in `project` and set its working directory to the project's `doc` folder.

**Working directory**: Where the assistant starts looking for files. Set it to `doc`, and that's where the assistant will look for `README.md`.

## 1. Where do you add an assistant?

There are two **+** buttons on the left. To work on a different project, click the **+** next to **Workspaces** and choose the new project's directory. To add an assistant to the current project, click the **+** next to the project name.

For this exercise, open `project` in your file manager and find or create the `doc` folder. Return to the workbench, hover over `project`, and click the **+** in that row.

<img src="images/04/add.png" width="280" alt="Click the plus button next to project">

## 2. Set the name and working directory

In **Add Agent**, select `driver:margatroid/assistant:dev`, expand **Advanced options**, and fill in the fields as shown:

<img src="images/04/new.png" width="580" alt="Node name docs, alias 文档助手, and working directory doc">

| Field | Example | Purpose |
| --- | --- | --- |
| Node name | `docs` | Forms part of the assistant's address, `/project/docs`. Choose a name unique to this workspace. |
| Alias | `文档助手` (Documentation Assistant) | Appears in the list on the left so you can recognize the assistant. |
| Sub working directory | `doc` | A path relative to the workspace. Enter `doc` to start in `project/doc` or `.` to start at the project root. |

Click **Start Agent**. Select **文档助手** on the left, then click **Info** at the top. You'll see both the alias and the address.

![Two assistants under project, with 文档助手 at /project/docs](images/04/address.png)

Return to **Driver**, click **Select model**, and choose `deepseek`, the route you configured in Chapter 1. Try sending:

> Suggest a title for my installation instructions.

Once you get a reply, switch between `assistant` and 文档助手. Each assistant keeps its own conversation history.

## 3. Change the display name

To the right of 文档助手, click **… → Rename alias**, change the alias to `项目文档` (Project Documentation), and click **Save**.

<img src="images/04/menu.png" width="280" alt="Open the menu next to 文档助手 and choose Rename alias"> <img src="images/04/rename.png" width="280" alt="Enter 项目文档 and click Save">

The list now shows 项目文档, but the address is still `/project/docs`. You can also change the workspace's display name by choosing **… → Rename alias** next to `project`.

## 4. Stop and restart an assistant

Wait for the assistant to finish its current work, then click **Ⅱ** (Stop agent) next to 项目文档. Wait for the green dot on the left to turn gray and the button on the right to change to **▶** (Start agent). Click it to restart the assistant.

<img src="images/04/stop.png" width="280" alt="Running assistant with a green dot and stop button"> <img src="images/04/restart.png" width="280" alt="Stopped assistant with a gray dot and start button">

Once the dot turns green again, select 项目文档. Your discussion about the installation instructions is still there, ready to continue.

![After restarting, 项目文档 still shows the previous conversation](images/04/resumed.png)

### Take an assistant to another workspace

Stop a regular assistant, click **… → Export agent** on the right, and save the `.mga` file locally. The desktop app opens a Save dialog on Windows, macOS, and Linux. On the web, browsers with a file picker ask where to save the file; others use your download settings. The original assistant stays in its workspace.

**Only import `.mga` packages from trusted sources.** Import starts the assistant. The built-in Assistant automatically runs custom initialization entries (`initialization.custom`), which can launch tools or external programs. Packages are compressed, not encrypted. Configuration overrides may contain credentials, and logs, snapshots and message pages may include sensitive content removed from the conversation.

In the destination workspace, click **+ → Add Agent → Advanced options** and select the file under **Import agent package (.mga)**. The workbench looks for a matching Driver installed on the destination computer. Keep the new node name and alias it assigns or enter your own, then choose an existing subdirectory in the destination project. When you submit the form, the workbench registers and starts the assistant under its new identity. If the import succeeds but startup fails, check the resources and start the already registered node.

The package carries conversations, snapshots, logs, usage and Agent configuration overrides. The destination Driver supplies defaults for fields without overrides. You can also import packages with a v11 database. [Upgrade the imported database](13-data.md) to v12 before starting it.

Check the new address and chat history in **Info**. If you see **Select model**, choose a local model route. Reconfigure extensions, credentials, and execution permissions locally as needed. Transfer project files separately. Paths and image links in past messages remain unchanged.

## 5. Archive an assistant you're done with (optional)

If you plan to resume the conversation later, stop at the previous step. Once a project is over, you can archive its assistant.

Click **… → Archive agent** next to the assistant to start archiving. When **Agent archived.** appears on the left, the assistant disappears from the list.

Margatroid keeps the archived data. You can reuse the node name `docs` for a new assistant and start a fresh conversation.

<img src="images/04/archived.png" width="280" alt="After archiving, only the original assistant remains under project">

**Delete workspace** in the workspace menu applies to the entire workspace. Once you confirm, Margatroid removes all Agent data managed by that workspace, including archives. The project folder and its files stay where they are.

---

[Previous: Server Configuration and Access Control](03-server.md) · [Next: Models and Inference](05-models.md) · [Contents](../README.md)
