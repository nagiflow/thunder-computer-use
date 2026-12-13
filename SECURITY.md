# Security

thunder-cu can do anything you can do in your apps, so treat it like giving a person your keyboard.

- It only acts through the MCP client that launched it. Use your client's tool-approval settings.
- Terminal apps are blocked by default (`THUNDER_ALLOW_TERMINALS=1` allows them). Add other sensitive apps to `THUNDER_DENY_APPS`.
- If you're using the target app, its actions are refused until you've been idle for 5 s.
- The browser bridge socket lives in `~/Library/Application Support/thunder-cu/` with mode 0600. Only the extension ID in the native messaging manifest can start the bridge.
- The clipboard is restored after `paste`.

To report a vulnerability, open a private security advisory on GitHub rather than a public issue.
