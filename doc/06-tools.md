# Chapter 6: Tools and Execution Permissions

[简体中文](zh-CN/06-tools.md)

Sometimes you want an assistant to read a file and suggest changes. Other times you want it to write the changes directly to the file. You can use the same assistant for both by changing its tool permissions.

## 1. See which tools the assistant has

Select `assistant` under `project`. In **Driver**, click **Resources Panel** below the message box.

![Resources Panel button below the message box on the left](images/06/entry.png)

Under **Sandbox** on the left, click `read_only`. Once a check mark appears next to it, look at the **Tools** list on the right.

**Sandbox**: The environment in which a tool runs. It controls which files the tool can read or write and whether it can access the network.

![read_only selected on the left and available tools listed on the right](images/06/tools.png)

**Usually, you just describe what you want and the model chooses the tools.** This table pairs everyday requests with tool names so you can identify them in screenshots and tool calls.

| What you want to do | Tool |
| --- | --- |
| List the files in a directory | `list_dir` |
| Search files for text | `grep` |
| Read text, images, audio, video or PDFs | `read_file` |
| Replace a passage in a file | `edit` |
| Create a file or replace its entire contents | `write_file` |
| Run a command | `bash_exec` on Linux and macOS, `pwsh_exec` on Windows |
| Open a persistent interactive terminal | `bash` on Linux and macOS, `pwsh` on Windows |
| Come back later to check progress | `alarm` |

The tools depend on the computer running the assistant. For example, if you connect from a Mac browser to a Windows server, the assistant uses PowerShell on the Windows server. To check the version, ask the assistant to inspect `$PSVersionTable.PSVersion`. When you import an assistant from an `.mga` file, the destination Driver supplies the platform defaults. Check any tool overrides carried in the package.

### Reading media

`read_file` returns a compressed preview of PNG, JPEG, GIF and WebP images by default. Ask for `compress: false` to read the original. When attaching images yourself, choose **+ → Upload original images without compression** before adding files. MP3, WAV, OGG, FLAC, M4A, MP4, WebM, MOV and PDF files are sent unchanged.

Each attachment must fit 10 MiB after Base64 encoding (7.5 MiB of file data). A message can include up to 8 attachments totaling 20 MiB before encoding. Trim large clips first. The model and route both need to support the media type; a successful file read alone does not mean the model saw the attachment.

### Ask the assistant to check back later

If a CI build is already running, you can say, “Check this build again in ten minutes. Don't poll in the meantime.” The assistant can set a one-time alarm:

```json
{"seconds":600,"message":"Check the results of CI run 12345 and report any failed steps to the user."}
```

`alarm` returns a task ID immediately. The assistant can end the current turn without making any model calls while it waits. When the alarm goes off, the reminder enters the same assistant's input queue. If the assistant is busy, it processes the reminder after the current turn ends. The new turn calls the model as usual.

You can set an alarm for 1 second to 7 days from now. Ask the assistant to use `task_finish` to cancel a pending alarm. Stopping or restarting the Agent clears its alarms. An alarm can't wake a server that has exited. If an older assistant lacks this tool, update the built-in resources, add `alarm = "tool:margatroid/alarm:dev"` under `[tools]` in **Advanced → Configuration**, and restart the assistant.

## 2. Try read-only mode

Even with `read_only` selected, `write_file` still appears in the list. Let's see what happens when you call it.

Click the message box and use `note.txt` from [Chapter 2](02-overview.md) again. Send:

> Please use read_file to read note.txt and tell me what it says.

Expand **1 tool call → read_file** to see the original file contents.

![read_file returns Margatroid from note.txt](images/06/read.png)

Now try writing a file. Choose a new filename because `write_file` replaces the entire contents of an existing file with that name. We'll use `test.txt`.

> Please use write_file to create test.txt in the current directory with the contents Margatroid.

Expand **1 tool call → write_file** for this turn. The red entry in the screenshot says `Permission denied`, meaning the read-only policy blocked the write.

![write_file returns Permission denied in read-only mode](images/06/denied.png)

## 3. Allow the assistant to write to the project directory

Open **Resources Panel** again and select `workspace_write`. The check mark indicates your current selection. The message `workspace_write saved for restart` means the setting will also apply the next time the assistant starts.

<img src="images/06/write.png" width="390" alt="Check mark next to workspace_write and save confirmation at the bottom">

The new permissions take effect the next time a tool starts. Terminals and background tasks already running keep the permissions they started with.

Return to the conversation and send:

> Please try again now.

Expand `write_file` and check `path` and `bytes`. `path` shows where the tool wrote the file, and `bytes` tells you how many bytes it wrote. Open `test.txt` at that location in your file manager. You should see `Margatroid`.

![Successful write showing the path to test.txt and the 10 bytes written](images/06/result.png)

## 4. Which setting should you use?

| Option | Permissions for the built-in assistant |
| --- | --- |
| `read_only` | Good for reading and reviewing. Tools can read files allowed by the policy. File writes and network access are restricted. |
| `workspace_write` | The default. Good for editing projects and running tests. Tools can write to the current working directory and `/tmp` and access the network. |
| `No Sandbox` | Tools run directly with the permissions of the system user running Margatroid. |

The working directory is the starting point for relative paths such as `note.txt`. Both built-in sandboxes allow tools to read some files outside the project directory. Content that tools read may go to the model provider as part of the conversation.

If you only want suggestions from now on, switch back to `read_only`.

---

[Previous: Models and Inference](05-models.md) · [Contents](../README.md) · [Next: Memory and Snapshots](07-memory.md)
