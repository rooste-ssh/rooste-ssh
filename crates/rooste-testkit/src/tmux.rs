//! A fake `tmux -CC` for the test server's shell: one session with a window
//! "shell" (pane `%1`) and a window "logs" (panes `%2` and `%3`, side by side).

const SHELL: &str = "0000,81x24,0,0,1";
const LOGS: &str = "0000,81x24,0,0{40x24,0,0,2,40x24,41,0,3}";

#[derive(Debug, Default)]
pub(crate) struct FakeTmux {
    replies: u32,
    current: u8,
    closed: Vec<u8>,
}

impl FakeTmux {
    /// What tmux writes when it starts.
    pub(crate) fn attach() -> (Self, String) {
        let mut tmux = Self {
            current: 1,
            ..Self::default()
        };
        let reply = tmux.reply("");
        (
            tmux,
            format!("\x1bP1000p{reply}%session-changed $0 main\r\n"),
        )
    }

    fn reply(&mut self, text: &str) -> String {
        self.replies += 1;
        let n = self.replies;
        format!("%begin 1 {n} 1\r\n{text}%end 1 {n} 1\r\n")
    }

    /// Answer one command. The second value is whether tmux exits.
    pub(crate) fn command(&mut self, line: &str) -> (String, bool) {
        let target = |line: &str| {
            let id = line.split(['%', '@']).nth(1)?;
            id.split(' ').next()?.parse::<u8>().ok()
        };
        let windows = [(1, SHELL, "shell"), (2, LOGS, "logs")];
        let open: Vec<_> = windows
            .into_iter()
            .filter(|(id, ..)| !self.closed.contains(id))
            .collect();
        let mut after = String::new();
        let text = match line.split(' ').next().unwrap_or_default() {
            "list-windows" => open
                .iter()
                .map(|(id, layout, name)| {
                    let active = u8::from(*id == self.current);
                    format!("@{id}|~|{active}|~|{layout}|~|{layout}|~|{id}|~|{name}\r\n")
                })
                .collect(),
            "list-panes" => [(1, 1, 81), (2, 2, 40), (2, 3, 40)]
                .into_iter()
                .filter(|(window, ..)| !self.closed.contains(window))
                .map(|(window, pane, cols)| {
                    let active = u8::from(pane != 3);
                    format!("@{window}|~|%{pane}|~|{active}|~|{cols}|~|24|~|/|~|\r\n")
                })
                .collect(),
            "display-message" => "0,1,0,0\r\n".into(),
            "capture-pane" => {
                let pane = target(line.rsplit("-t ").next().unwrap_or_default());
                format!(
                    "this is pane {}\r\n{}",
                    pane.unwrap_or(0),
                    "\r\n".repeat(23)
                )
            }
            "select-window" => {
                self.current = target(line).unwrap_or(1);
                after = format!("%session-window-changed $0 @{}\r\n", self.current);
                String::new()
            }
            "rename-window" => {
                let name = line.rsplit(' ').next().unwrap_or_default();
                after = format!(
                    "%window-renamed @{} {}\r\n",
                    target(line).unwrap_or(1),
                    name.trim_matches(['\'', '"'])
                );
                String::new()
            }
            "kill-window" => {
                let window = target(line).unwrap_or(1);
                self.closed.push(window);
                self.current = 3 - window;
                after = format!("%window-close @{window}\r\n");
                String::new()
            }
            "detach-client" => return ("%exit\r\n\x1b\\".into(), true),
            _ => String::new(),
        };
        (self.reply(&text) + &after, false)
    }
}
