-- The functions of a spec (scripting.md §7.7), for the state of a resource whose tests run.
local note, count, ask, answer, convar = ...

local globals, error, type, typeof = _G, error, type, typeof
local pairs, next, tostring, format = pairs, next, tostring, string.format
local concat, sort = table.concat, table.sort
local Wait, SetTimeout = Wait, SetTimeout

local function same(left, right)
    if left == right then return true end
    if type(left) ~= "table" or type(right) ~= "table" then return false end
    for key, value in pairs(left) do
        if not same(value, right[key]) then return false end
    end
    for key in pairs(right) do
        if left[key] == nil then return false end
    end
    return true
end

local function show(value, depth)
    if type(value) == "string" then return format("%q", value) end
    if type(value) ~= "table" then return tostring(value) end
    if next(value) == nil then return "{}" end
    if depth == 0 then return "{...}" end
    local fields = {}
    for key, field in pairs(value) do
        fields[#fields + 1] = `{tostring(key)} = {show(field, depth - 1)}`
    end
    -- The order of a table is an accident.
    sort(fields)
    return `\{ {concat(fields, ", ")} \}`
end

-- What the running test waits for besides its own end.
local running = { open = 0 }

function globals.Test(name, run)
    if type(name) ~= "string" or type(run) ~= "function" then
        error("Test takes a name and a function", 2)
    end
    local taken = note(name, function()
        local own = { open = 0 }
        running = own
        run()
        while own.open > 0 do Wait(0) end
    end)
    if not taken then error("Test works while the file is read, not in another test", 2) end
end

function globals.Expect(value)
    local place = {}
    function place.toBe(self, expected)
        if self ~= place then error("call it with a colon, as in Expect(value):toBe(1)", 2) end
        count()
        if not same(value, expected) then
            error(`expected {show(expected, 3)}, got {show(value, 3)}`, 2)
        end
    end
    return place
end

function globals.ExpectType(value, expected)
    count()
    if typeof(value) ~= expected then
        error(`expected a value of type {tostring(expected)}, got {typeof(value)} {show(value, 3)}`, 2)
    end
end

function globals.After(milliseconds, run)
    if type(run) ~= "function" then error("After takes milliseconds and a function", 2) end
    local own = running
    own.open += 1
    SetTimeout(milliseconds, function()
        run()
        own.open -= 1
    end)
end

function globals.MockConvar(name, value)
    local is_asked, ticket = convar(name, value)
    if not is_asked then error(ticket, 2) end
    while true do
        Wait(0)
        local is_done, _, why = answer(ticket)
        if why then error(why, 2) end
        if is_done then return end
    end
end

function globals.MockEvent(name, payload)
    local is_asked, ticket = ask(name, payload)
    if not is_asked then error(ticket, 2) end
    while true do
        Wait(0)
        local is_done, value, why = answer(ticket)
        if is_done then return value, why end
    end
end
