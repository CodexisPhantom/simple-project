# Tests

## You will have

Tests that run both sides of your resource without the game.

## Run them

`sixm test phone` runs the files in `tests/`, without the game, without a browser and without a second player.
A file named `server…_spec.lua` is one more script on a server with one player on it, and one named
`client…_spec.lua` is one more on a client. No manifest lists them, so nobody else gets them.

```lua title="phone/tests/server_spec.lua"
Test("a message is counted", function()
    local before = exports.phone:sent()
    Expect(MockEvent("phone:send", { to = 1, text = "hello" })):toBe(true)
    Expect(exports.phone:sent()):toBe(before + 1)
end)
```

`MockEvent` is the other side: the client in a server test, and the server or the page in a client test. What
it says goes through the same checks as from a real one. It returns `true` for an event, the answer of the
script for a page, and `nil` with the reason when it was refused. Two more functions,
`After(milliseconds, run)` and `ExpectType(value, "number")`, do what their names say.

`MockConvar("greeting", "hello")` gives a convar a value from then on. In a server test it is like
a line of `[convars.server]`, and in a client test like one of `[convars.shared]`.

- `Wait(30000)` in a test is over at once. A test that needs more than a minute of that time fails.
- A test may do what its resource may do, and all it asks for is granted.
- A test fails when anything in the resource raises an error while it runs.
- Each file starts with a new server or client. The tests in one file share it.
- What `dependencies` names has to be in a folder beside the resource.

The report has a line per test in the [Test Anything Protocol](https://testanything.org), and the exit code
is 1 when one failed:

```text
ok 1 - tests/client_spec.lua: the page sends a message
```

## Recap

- Tests are in `tests/`, in files named `server…_spec.lua` or `client…_spec.lua`.
- `MockEvent` plays the other side.
- Waiting takes no time in a test.

## Next

- [Shipping](shipping.md)
- [Cookbook](cookbook.md)
