//! Resources with tests, from their files to the report.

use std::fs;
use std::path::PathBuf;

use sixm_spec::{Error, Summary, run};

/// A resource, in a folder that goes with it.
struct Resource(PathBuf);

impl Resource {
    fn new(tag: &str, manifest: &str) -> Self {
        let name = format!("sixm-spec-{tag}-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&folder);
        let head = "manifest_version = 1\nname = \"exam\"\nversion = \"1.0.0\"\n";
        let resource = Self(folder);
        resource.with("exam/resource.toml", &format!("{head}{manifest}"))
    }

    fn with(self, path: &str, text: &str) -> Self {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().expect("a folder")).expect("a folder");
        fs::write(path, text).expect("written");
        self
    }

    fn run(&self) -> (Result<Summary, Error>, String) {
        let mut out = Vec::new();
        let summary = run(&self.0.join("exam"), &mut out);
        (summary, String::from_utf8(out).expect("text"))
    }

    /// Runs it, and expects this many tests to fail.
    fn failing(&self, failed: u32) -> String {
        let (summary, text) = self.run();
        assert_eq!(summary.expect("a report").failed, failed, "{text}");
        text
    }
}

impl Drop for Resource {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The lines of a report that say how a test went.
fn results(text: &str) -> Vec<&str> {
    let lines = text.lines();
    let lines = lines.filter(|it| it.starts_with("ok ") || it.starts_with("not ok "));
    lines.collect()
}

#[test]
fn files_go_by_name_and_tests_in_order() {
    let test = |name: &str| format!("Test('{name}', function() end)");
    let resource = Resource::new("order", "")
        .with("exam/tests/server_b_spec.lua", &(test("3") + &test("4")))
        .with("exam/tests/server_a_spec.lua", &test("2"))
        .with("exam/tests/client_spec.lua", &test("1"))
        .with("exam/tests/helpers.lua", "error('no test')");
    let text = resource.failing(0);
    let expected = [
        "ok 1 - tests/client_spec.lua: 1",
        "ok 2 - tests/server_a_spec.lua: 2",
        "ok 3 - tests/server_b_spec.lua: 3",
        "ok 4 - tests/server_b_spec.lua: 4",
    ];
    assert_eq!(results(&text), expected, "{text}");
    assert_eq!(text, resource.failing(0), "each run says the same");
}

#[test]
fn what_goes_wrong_is_a_failure_and_the_rest_runs() {
    let resource = Resource::new("failure", "")
        .with("exam/tests/server_a_spec.lua", "local = 3")
        .with("exam/tests/server_b_spec.lua", "error('while it is read')")
        .with("exam/tests/server_c_spec.lua", "local nothing = 1")
        .with(
            "exam/tests/server_d_spec.lua",
            r#"
Test("throws", function() error("oh no") end)
Test("is wrong", function()
    Expect({ a = 1 }):toBe({ a = 2 })
end)
Test("another thread throws", function()
    CreateThread(function() error("elsewhere") end)
    Wait(100)
end)
Test("never ends", function() while true do Wait(1000) end end)
Test("never waits", function() while true do end end)
Test("is right", function() Expect(1):toBe(1) end)
"#,
        );
    let text = resource.failing(8);
    let results = results(&text);
    assert_eq!(results.len(), 9, "{text}");
    assert_eq!(results[8], "ok 9 - tests/server_d_spec.lua: is right");
    for expected in [
        "tests/server_a_spec.lua:1",
        "while it is read",
        "it has no Test",
        "message: \"oh no\"\n  at: \"tests/server_d_spec.lua:2\"",
        "expected { a = 2 }, got { a = 1 }",
        "\"tests/server_d_spec.lua:4\"",
        "elsewhere",
        "it did not end within 60 seconds",
        "1..9\n# 9 tests, 8 failed, 2 checks\n",
    ] {
        assert!(text.contains(expected), "{expected} is not in {text}");
    }
}

#[test]
fn without_a_test_there_is_an_error() {
    let resource = Resource::new("none", "");
    let (summary, text) = resource.run();
    assert!(matches!(summary, Err(Error::NoSpecs(_))), "{summary:?}");
    assert_eq!(text, "", "no report");
    let resource = resource.with("exam/tests/phone_spec.lua", "");
    let error = resource.run().0.expect_err("nobody knows the side");
    assert!(error.to_string().contains("server or client"), "{error}");
}

#[test]
fn a_server_has_its_state_its_player_and_its_neighbours() {
    let manifest = r#"
server_scripts = ["main.lua"]
dependencies = ["bank@^2"]
capabilities = ["kvp.read", "kvp.write", "net.trigger", "players.read", "statebag.read", "statebag.write"]

[[events]]
name = "exam:buy"
direction = "client_to_server"
fields = { price = "u32:0..100" }

[[commands]]
name = "weather"
args = { sky = "string:1..16" }
"#;
    let resource = Resource::new("server", manifest)
        .with(
            "bank/resource.toml",
            "manifest_version = 1\nname = \"bank\"\nversion = \"2.0.0\"\n\
             server_scripts = [\"bank.lua\"]\n[[exports]]\nname = \"balance\"\n\
             side = \"server\"\nreturns = \"u32\"\n",
        )
        .with(
            "bank/bank.lua",
            "exports('balance', function() return 40 end)",
        )
        .with(
            "exam/main.lua",
            r#"
RegisterCommand("weather", function(_, args)
    GlobalState.weather = { value = args.sky, replicated = true }
end)
RegisterNetEvent("exam:buy")
AddEventHandler("exam:buy", function(bought, player)
    Player(player).state.spent = { value = bought.price, replicated = true }
end)
"#,
        )
        .with(
            "exam/tests/server_spec.lua",
            r#"
Test("a command changes the state", function()
    ExecuteCommand(nil, "weather rain")
    Wait(0)
    Expect(GlobalState.weather):toBe("rain")
end)
Test("a player says something", function()
    local player = GetPlayers()[1]
    Expect(GetPlayerName(player)):toBe("player")
    Expect(MockEvent("exam:buy", { price = 7 })):toBe(true)
    Expect(Player(player).state.spent):toBe(7)
end)
Test("what a client may not say", function()
    local value, why = MockEvent("exam:buy", { price = 101 })
    Expect(value):toBe(nil)
    ExpectType(why, "string")
    Expect(Player(1).state.spent):toBe(7)
end)
Test("another resource answers", function()
    Expect(exports.bank:balance()):toBe(40)
end)
Test("an hour is over at once", function()
    local since = GetGameTimer()
    Wait(30000)
    ExpectType(GetGameTimer() - since, "number")
    Expect(GetGameTimer() - since >= 30000):toBe(true)
end)
Test("what is stored is new for each file", function()
    Expect(GetResourceKvp("mark")):toBe(nil)
    SetResourceKvp("mark", "1")
    Expect(GetResourceKvp("mark")):toBe("1")
end)
"#,
        )
        .with(
            "exam/tests/server_too_spec.lua",
            "Test('nothing is left', function() Expect(GetResourceKvp('mark')):toBe(nil)\n\
             Expect(GlobalState.weather):toBe(nil) end)",
        );
    let started = std::time::Instant::now();
    let text = resource.failing(0);
    assert!(text.contains("1..7\n"), "{text}");
    assert!(started.elapsed().as_secs() < 20, "nobody waits for a Wait");

    let _ = fs::remove_dir_all(resource.0.join("bank"));
    let error = resource.run().0.expect_err("the bank is gone");
    assert!(error.to_string().contains("bank"), "{error}");
}

#[test]
fn a_client_has_a_game() {
    let manifest = r#"capabilities = ["game.read", "game.spawn", "game.write"]"#;
    let resource = Resource::new("client", manifest).with(
        "exam/tests/client_spec.lua",
        r#"
Test("a ped goes where it is put", function()
    local at = vector.create(10, 20, 30)
    local ped = CreatePed({ model = 1, at = at, heading = 90 })
    Expect(GetEntityCoords(ped)):toBe(at)
    SetEntityCoords(ped, at + vector.create(5, 0, 0))
    Wait(100)
    Expect(GetEntityCoords(ped)):toBe(vector.create(15, 20, 30))
    DeleteEntity(ped)
end)
"#,
    );
    resource.failing(0);
}

#[test]
fn a_page_is_there_without_a_browser() {
    let manifest = r#"
client_scripts = ["main.lua"]
files = ["index.html"]
ui_page = "index.html"
capabilities = ["ui.page"]

[[ui_callbacks]]
name = "show"
direction = "script_to_page"
fields = { title = "string:1..16" }

[[ui_callbacks]]
name = "add"
direction = "page_to_script"
fields = { left = "u32:0..9", right = "u32:0..9" }
returns = "u32"

[[ui_callbacks]]
name = "spare"
direction = "page_to_script"

[[ui_callbacks]]
name = "broken"
direction = "page_to_script"
"#;
    let resource = Resource::new("page", manifest)
        .with("exam/index.html", "<!doctype html>")
        .with(
            "exam/main.lua",
            r#"
RegisterNUICallback("add", function(of) return of.left + of.right end)
RegisterNUICallback("broken", function() Wait(1e9) end)
SetNuiPageVisible(true)
"#,
        )
        .with(
            "exam/tests/client_spec.lua",
            r#"
local function refused(name, payload, expected)
    local value, why = MockEvent(name, payload)
    Expect(value):toBe(nil)
    Expect(why):toBe(expected)
end
Test("the page asks", function()
    SendNUIMessage({ title = "hello" })
    Expect(MockEvent("add", { left = 2, right = 3 })):toBe(5)
end)
Test("a page can be wrong", function()
    refused("nothing", {}, "unknown_callback")
    refused("spare", {}, "unknown_callback")
    refused("add", { left = 10, right = 3 }, "invalid_payload")
    refused("add", "{ not JSON", "invalid_payload")
    -- Right but for its size.
    refused("add", '{"left":1,"right":1' .. string.rep(" ", 70000) .. "}", "invalid_payload")
end)
Test("a page can be slow", function() refused("broken", {}, "busy") end)
Test("a page can be too fast", function()
    Wait(2000)
    local answers = {}
    for _ = 1, 35 do
        CreateThread(function()
            local _, why = MockEvent("add", { left = 1, right = 1 })
            answers[#answers + 1] = why or "fine"
        end)
    end
    Wait(500)
    table.sort(answers)
    Expect(#answers):toBe(35)
    Expect(answers[1]):toBe("fine")
    Expect(answers[35]):toBe("rate_limited")
end)
"#,
        );
    let text = resource.failing(0);
    assert!(text.contains("1..4\n"), "{text}");
}

#[test]
fn a_test_sets_the_convars_that_both_sides_read() {
    let resource = Resource::new("convars", "capabilities = [\"convar.write\"]\n")
        .with(
            "exam/tests/server_spec.lua",
            r#"
Test("the server reads and writes them", function()
    Expect(GetConvar("greeting")):toBe(nil)
    Expect(GetConvarInt("cars", 3)):toBe(3)
    MockConvar("greeting", "hello")
    MockConvar("cars", "12")
    Expect(GetConvar("greeting")):toBe("hello")
    Expect(GetConvarInt("cars", 3)):toBe(12)
    SetConvar("greeting", "bye")
    Expect(GetConvar("greeting")):toBe("bye")
end)
"#,
        )
        .with(
            "exam/tests/client_spec.lua",
            r#"
Test("the client reads what the server replicates", function()
    Expect(GetConvar("greeting")):toBe(nil)
    MockConvar("greeting", "hello")
    Expect(GetConvar("greeting")):toBe("hello")
    Expect(pcall(MockConvar, "a name", "x")):toBe(false)
end)
"#,
        );
    let text = resource.failing(0);
    assert!(text.contains("1..2\n"), "{text}");
}

#[test]
fn a_server_test_makes_reads_and_removes_vehicles() {
    let resource = Resource::new("cars", "capabilities = [\"game.spawn\", \"game.read\"]\n").with(
        "exam/tests/server_spec.lua",
        r#"
Test("the server has what it made", function()
    local at = vector.create(1, 2, 3)
    local car = CreateVehicle({ model = "sultan", at = at, heading = 90 })
    Expect(GetEntityCoords(car)):toBe(at)
    Expect(GetEntityHeading(car)):toBe(90)
    Expect(GetEntityCoords(GetPlayerPed(1))):toBe(vector.zero)
    DeleteEntity(car)
    Expect(pcall(GetEntityCoords, car)):toBe(false)
end)
"#,
    );
    let text = resource.failing(0);
    assert!(text.contains("1..1\n"), "{text}");
}
