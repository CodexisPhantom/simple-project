-- Runs once in each new state, before any script, while the libraries are still whole. It puts
-- guards in front of the few calls that nothing could stop once they run (scripting.md §4.2).
-- `sandbox.rs` then removes everything that is not on its list.
local host = ...

local globals = _G
local error, tostring, type = error, tostring, type
local byte, sub = string.byte, string.sub

-- Counts what a script tried, and fails at the line that called the guard. A script may catch this.
local function refuse(message)
    host.refuse(message)
    error(message, 3)
end

-- Compiling is one step for the budget, whatever the size.
function globals.load(chunk, name, _, env)
    if type(chunk) ~= "string" then refuse("load takes a string only") end
    -- Bytecode of Luau starts with a small number, and that of Lua with an escape.
    local first = byte(chunk) or 32
    if first < 9 or first == 27 then refuse("bytecode chunks are refused") end
    if #chunk > host.max_chunk then
        refuse("a chunk of load is larger than " .. host.max_chunk .. " bytes")
    end
    if env ~= nil then error("load always uses the globals of the resource", 2) end
    return host.compile(chunk, sub(tostring(if name == nil then "chunk" else name), 1, 40))
end
globals.loadstring = globals.load

-- A stopped collector would turn the memory cap into a wall, and a full collection is one step.
function globals.collectgarbage(option)
    if option ~= "count" then
        refuse("collectgarbage only takes \"count\"")
    end
    return host.used_memory() / 1024
end

-- These two compare the whole text at each position. A search with a pattern can be stopped.
for _, name in { "find", "split" } do
    local search = string[name]
    string[name] = function(subject, wanted, ...)
        if type(wanted) == "string" and #wanted > host.max_wanted then
            refuse(`string.{name} looks for more than {host.max_wanted} bytes`)
        end
        return search(subject, wanted, ...)
    end
end

-- What scripts for Lua call. `debug.info` is the one of Luau.
debug.getinfo = host.getinfo
