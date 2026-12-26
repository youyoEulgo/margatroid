Open a persistent interactive Windows PowerShell 5.1 ConPTY session with {}. task_return supplies the task_id and the terminal keeps running. Send {text: string, enter?: boolean} through task_send. Setting enter=true appends a carriage return.

Run commands with their normal output. Read screen updates with task_read on the same task_id. Each read advances the shared cursor. Append output by default. When replaced=true, replace the previous display with the new output. The cache retains a bounded terminal display. Use output filtering or durable log files only when the user's task specifically calls for them.

Shell exit finishes the task. task_finish stops it and cleans up its processes.
