# A page

A resource can have one page of HTML over the game, its `ui_page`. The messages between the page and the scripts
are declared like events:

```toml title="phone/resource.toml"
[[ui_callbacks]]
name = "send"
direction = "page_to_script"
fields = { to = "u32", text = "string:1..280" }
returns = "bool"
```

A client script answers the page:

```lua title="phone/client/main.lua"
RegisterNUICallback("send", function(message: Callback_send): boolean
    SetNuiFocus(false, false)
    TriggerServerEvent("phone:send", { to = message.to, text = message.text })
    return true
end)
```

The page calls it with `fetch`:

```js title="phone/ui/app.js"
form.addEventListener("submit", (event) => {
  event.preventDefault();
  const message = { to: Number(form.elements.to.value), text: form.elements.text.value };
  fetch("https://phone.sixm/__callback/send", { method: "POST", body: JSON.stringify(message) });
});
```

`sixm new panel --template ui` makes a page that works. How pages run, what they may load and how focus works
is in [ui.md](../../plan/ui.md). `SetNuiFocus` is a request: a player who holds Escape for 2 s always has the
keyboard and the mouse back, and for the next 5 s every request is refused. `ui:focus_lost` says so with
`escape`; do not ask again from its handler. A player who goes to another program has them back too, and
`ui:focus_lost` says `revoked`. A client without a browser says so once in its log and drops what the scripts do
with their page. The scripts run on.

## Next

- [Tests](testing.md)
- [Script API: ui](../../api/ui.md)
