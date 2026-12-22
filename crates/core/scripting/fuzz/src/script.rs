//! Luau made from bytes. The same bytes give the same script.

use std::fmt::Write as _;

use crate::{FIELDS, NOTES, WORDS};

/// The input, read from the front. It never ends: what is missing is zero.
pub(crate) struct Input<'a>(&'a [u8]);

impl<'a> Input<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self(data)
    }

    pub(crate) fn byte(&mut self) -> u8 {
        self.0.split_off_first().copied().unwrap_or(0)
    }

    /// Up to 63 bytes, or all that is left.
    pub(crate) fn bytes(&mut self) -> &'a [u8] {
        let most = match usize::from(self.byte()) {
            it @ 0..64 => it,
            _ => usize::MAX,
        };
        let taken = most.min(self.0.len());
        self.0.split_off(..taken).unwrap_or_default()
    }

    pub(crate) fn text(&mut self) -> String {
        match self.byte() % 3 {
            0 => WORDS[usize::from(self.byte()) % WORDS.len()].to_owned(),
            _ => String::from_utf8_lossy(self.bytes()).into_owned(),
        }
    }

    pub(crate) fn integer(&mut self) -> i64 {
        i64::from_le_bytes(std::array::from_fn(|_| self.byte()))
    }

    pub(crate) fn float(&mut self) -> f64 {
        f64::from_bits(self.integer() as u64)
    }
}

/// What a script starts with: the functions of the host by number, and values that fight back.
/// Each new function of the host is among them without a change here.
fn prelude() -> String {
    let mut text = String::from(
        r#"
local names = {}
for name, value in _G do
    if (string.match(name, "^[A-Z]") or name == "write" or name == "exports") and type(value) == "function" then
        table.insert(names, name)
    end
end
table.sort(names)
local function f(number) return _G[names[number % #names + 1]] end
local function hostile()
    -- The glue reads a table as any script does. What is written in Rust must not run one.
    local fail = function()
        if debug.info(2, "s") == "[C]" then escaped = "code ran while the host read" end
    end
    return setmetatable({ text = "a" }, {
        __index = fail, __len = fail, __iter = fail, __call = fail, __eq = fail, __tostring = fail,
        __newindex = fail, __concat = fail, __type = "vector",
    })
end
local cycle = {} cycle[1] = cycle cycle.text = cycle
local last
local function call(what, ...)
    local answer = table.pack(pcall(what, ...))
    last = answer[2]
end
local function try(run) call(CreateThread, function() pcall(run) end) end
"#,
    );
    let _ = writeln!(text, "local fields = {{");
    for (name, kind) in FIELDS.iter() {
        let _ = writeln!(text, "    {name} = \"{kind}\",");
    }
    let _ = write!(
        text,
        r#"}}
for _, event in {{ "phone:up", "phone:down" }} do
    pcall(RegisterNetEvent, event)
    pcall(AddEventHandler, event, function(it, source)
        -- Without a source it is one of this side, which anything may be in.
        if source == nil then return end
        for name, value in it do
            if type(value) ~= fields[name] then escaped = `{{name}} is a {{type(value)}}` end
        end
        if #it.text < 1 or #it.text > 32 then escaped = "a text beyond its range" end
        if it.n and not (it.n >= 1 and it.n <= 9) then escaped = "a number beyond its range" end
        if it.f and not (it.f >= -1 and it.f <= 1) then escaped = "a float beyond its range" end
    end)
end
pcall(RegisterCommand, "dial", function(_, it) if it.sub ~= "a" and it.sub ~= "b" then escaped = "a sub" end end)
pcall(exports, "all", function(...) return ... end)
local function file(path)
    local is_read, text = pcall(LoadResourceFile, path)
    if is_read and text ~= "{NOTES}" then escaped = "a file" end
end
"#
    );
    text
}

/// Up to 16 calls of the host.
pub(crate) fn calls(input: &mut Input<'_>) -> String {
    let mut text = prelude();
    for _ in 0..=input.byte() % 16 {
        text.push_str("try(function() ");
        match input.byte() % 8 {
            0 => {
                let (bag, id) = (input.byte() % 3, value(input, 0));
                let bag = match bag {
                    0 => "GlobalState".to_owned(),
                    1 => format!("Entity({id}).state"),
                    _ => format!("Player({id}).state"),
                };
                let (key, value) = (value(input, 0), value(input, 0));
                let _ = write!(text, "local s = {bag} s[{key}] = {value} last = s[{key}]");
            }
            1 => {
                let (resource, name) = (value(input, 0), value(input, 0));
                let _ = write!(text, "local r = exports[{resource}] last = r[{name}](r");
                arguments(input, &mut text);
            }
            2 => {
                let _ = write!(text, "file({})", value(input, 0));
            }
            // Close enough to what the schema wants to get through now and then.
            3 => {
                let send = [
                    "TriggerClientEvent, \"phone:down\", 1",
                    "TriggerServerEvent, \"phone:up\"",
                ];
                let send = send[usize::from(input.byte() % 2)];
                let _ = write!(text, "call({send}, {{ text = \"ab\"");
                for _ in 0..input.byte() % 3 {
                    let field = FIELDS.keys().nth(usize::from(input.byte()) % FIELDS.len());
                    let field = field.expect("one of them");
                    let _ = write!(text, ", {field} = {}", value(input, 1));
                }
                text.push_str(" })");
            }
            _ => {
                let _ = write!(text, "call(f({})", input.byte());
                arguments(input, &mut text);
            }
        }
        text.push_str(" end)\n");
    }
    text
}

fn arguments(input: &mut Input<'_>, text: &mut String) {
    for _ in 0..input.byte() % 6 {
        let _ = write!(text, ", {}", value(input, 0));
    }
    text.push(')');
}

/// An expression. `depth` ends the nesting.
fn value(input: &mut Input<'_>, depth: u8) -> String {
    match input.byte() % 24 {
        0 => "nil".to_owned(),
        1 => "true".to_owned(),
        2 => "false".to_owned(),
        3..=5 => (input.byte() % 4).to_string(),
        6 => NUMBERS[usize::from(input.byte()) % NUMBERS.len()].to_owned(),
        7 => format!(
            "string.unpack(\"<d\", {})",
            literal(&input.integer().to_le_bytes())
        ),
        8..=11 => literal(WORDS[usize::from(input.byte()) % WORDS.len()].as_bytes()),
        12 => literal(input.bytes()),
        13 => format!(
            "string.rep({}, {})",
            literal(input.bytes()),
            1_u32 << (input.byte() % 18)
        ),
        14 => {
            let parts = [(); 3].map(|()| input.byte() % 8);
            format!("vector.create({}, {}, {})", parts[0], parts[1], parts[2])
        }
        15 => "hostile()".to_owned(),
        16 => "cycle".to_owned(),
        17 => "last".to_owned(),
        18 => "function(...) last = ... return ... end".to_owned(),
        19 => ["coroutine.create(print)", "buffer.create(8)", "0/0", "f"]
            [usize::from(input.byte() % 4)]
        .to_owned(),
        20 | 21 if depth < 3 => {
            let items = (0..input.byte() % 5).map(|_| value(input, depth + 1));
            let items: Vec<_> = items.collect();
            // A `nil` in the middle makes a hole, which a script can make too.
            format!("{{ {} }}", items.join(", "))
        }
        _ if depth < 3 => {
            let mut fields = String::from("{ text = \"a\", ");
            for _ in 0..input.byte() % 5 {
                let key = literal(WORDS[usize::from(input.byte()) % WORDS.len()].as_bytes());
                let _ = write!(fields, "[{key}] = {}, ", value(input, depth + 1));
            }
            fields + "}"
        }
        _ => "{}".to_owned(),
    }
}

const NUMBERS: [&str; 14] = [
    "0/0",
    "1/0",
    "-1/0",
    "-0.0",
    "0.5",
    "-1",
    "255",
    "256",
    "4294967295",
    "4294967296",
    "9007199254740992",
    "9007199254740994",
    "1e308",
    "5e-324",
];

/// A string of these bytes, whatever they are.
fn literal(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() + 2);
    text.push('"');
    for byte in bytes {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b' ' => text.push(char::from(*byte)),
            _ => {
                let _ = write!(text, "\\x{byte:02x}");
            }
        }
    }
    text.push('"');
    text
}

/// Gives `data` to `load`, as the chunk and as its name, and looks at what it is called then.
pub(crate) fn loads(data: &[u8]) -> String {
    let data = literal(data);
    format!(
        r#"
local data = {data}
local is_loaded, chunk, why = pcall(load, data, data)
if is_loaded and chunk == nil and type(why) ~= "string" then escaped = "no reason" end
if string.byte(data) and (string.byte(data) < 9 or string.byte(data) == 27) and is_loaded then
    escaped = "bytecode"
end
local named = load("return 1", data)
if not string.find(debug.info(named, "s"), "^phone/load%(") then escaped = debug.info(named, "s") end
"#
    )
}
