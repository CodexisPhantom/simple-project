-- Runs once in each new state, after the sandbox, and makes the functions of the host globals.
-- The wrapper is Luau so that what fails is raised as text, with the line that called.
local names, call = ...

local globals, error, find, sub = _G, error, string.find, string.sub

local function settle(is_done, ...)
    if is_done then return ... end
    error((...), 3)
end

local yield = coroutine.yield

-- `Entity.state.get` is `get` in a table in a table.
local function resolve(path)
    local place, name = globals, path
    while true do
        local dot = find(name, ".", 1, true)
        if not dot then return place, name end
        local outer = sub(name, 1, dot - 1)
        place[outer] = place[outer] or {}
        place, name = place[outer], sub(name, dot + 1)
    end
end

for index, path in names do
    local place, name = resolve(path)
    if path == "Wait" then
        -- The host noted when to go on. Only the thread itself can stop.
        place[name] = function(...)
            settle(call(index, ...))
            yield()
        end
    else
        place[name] = function(...)
            return settle(call(index, ...))
        end
    end
end
