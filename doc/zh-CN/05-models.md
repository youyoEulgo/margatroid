# 第五章：模型与推理

[English](../05-models.md) · 简体中文

第一章里，你给 `deepseek-flash` 起了个名字 `deepseek`。这次用同一个模型和 API Key，再配一个关闭思考模式的选项 `deepseek-quick`，方便翻译、改标题时直接切换。

## 1. 找到模型设置

点击工作台右上角的设置按钮，选择 **Models**。滚动到第一条配置下方，点击 **Add route**。

**路由（Route）**：一套可以在聊天框里选用的模型设置。同一个模型可以有多条路由。

换电脑或删除路由后，如果保存的路由在本机找不到，内置助手会在启动时清除原来的模型选择，保留温度等推理参数。看到 **Select model** 时，选择本机可用的路由即可继续原来的对话。

![点击左下角的 Add route](../images/05/first.png)

## 2. 添加一个关闭思考的路由

在 **Route 2** 中填写下面这些内容。**Route id** 是菜单里的名字，**Model name** 是服务商提供的模型 ID。

| 字段 | 填写内容 |
| --- | --- |
| Route id | `deepseek-quick` |
| Model name | `deepseek-flash` |
| Provider | `deepseek` |
| API type | `chat_completions` |
| Base URL | `https://api.deepseek.com` |
| API key | 从密码管理器粘贴第一章用的密钥 |
| Context window | `1m` |
| Thinking | `disabled` |
| Reasoning effort | `Default` |

**上下文窗口（Context window）**：模型一次能处理的最大内容量。`1m` 表示一百万个 token。

![新增 deepseek-quick 路由，Thinking 选择 disabled](../images/05/saved.png)

点击 **Save models**，看到保存提示后关闭设置。

**Save models** 保存的是这台服务上所有助手共用的模型列表。接下来，给 `assistant` 选用刚添加的配置。

## 3. 切换当前助手的路由

选中 `assistant`，回到 **Driver**。点击输入框右下角的 `deepseek`，选择 `deepseek-quick`。

![模型菜单中同时显示 deepseek 和 deepseek-quick](../images/05/choose.png)

选择完成后打开 **Info**，查看当前模型：

![Info 面板显示当前模型为 deepseek-quick，Thinking 为 disabled](../images/05/info.png)

**Model** 显示 `deepseek-quick`，**Thinking / effort** 显示 `disabled · —`。其他助手继续使用各自选好的配置。

## 4. 发送一条消息

回到 Driver，发送：

> 把“安装并启动 Margatroid”翻译成英文。

![翻译示例：Install and run Margatroid.](../images/05/answer.png)

打开 **Info → Usage**，查看当前助手的累计用量。切换模型后，用量继续累加。

- **Inferences**：成功调用模型的次数。
- **Input tokens**：发给模型的内容量。
- **Output tokens**：模型生成的内容量。

**Token**：模型处理文字时使用的小片段，可能是一个字，也可能是一个词的一部分。

![示例助手的累计用量：一次推理，输入 6,745 tokens，输出 25 tokens](../images/05/usage.png)

## 5. 再切回 deepseek

点击输入框右下角的 `deepseek-quick`，选回 `deepseek`，接着问：

> 把刚才的英文改成适合 README 的小标题。

助手会沿用刚才的对话。第一章的 **Thinking** 设为 `Default`，由服务商决定默认模式。

想明确开启思考时，在第一条配置中把 **Thinking** 设为 `enabled`，再把 **Reasoning effort** 设为 `high` 或 `max`，点击 **Save models**。

参考：[DeepSeek 思考模式](https://api-docs.deepseek.com/zh-cn/guides/thinking_mode/)。

---

[上一章：管理工作区与 Agent](04-workspace.md) · [返回目录](README.md) · [下一章：工具与执行权限](06-tools.md)
