-- Runs once in each new state, after the sandbox, and makes the functions of the host globals.
-- The wrapper is Luau so that what fails is raised as text, with the line that called.
local names, call = ...

local globals, error, find, sub = _G, error, string.find, string.sub
local select, setmetatable, rawset, tostring = select, setmetatable, rawset, tostring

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

-- `exports("name", fn)` offers a function, and `exports.other:name(...)` calls one of another
-- resource. The host knows arguments by name or by position, and the answer as `result`.
local function exports_of(register, ask)
    local function target(resource)
        local place = {}
        return setmetatable(place, {
            __index = function(_, name)
                local function run(self, ...)
                    if self ~= place then
                        error(`call it with a colon, as in exports.{resource}:{name}()`, 2)
                    end
                    local args = {}
                    for position = 1, select("#", ...) do
                        args[tostring(position)] = (select(position, ...))
                    end
                    return settle(call(ask, resource, name, args)).result
                end
                rawset(place, name, run)
                return run
            end,
        })
    end
    return setmetatable({}, {
        __call = function(_, ...)
            return settle(call(register, ...))
        end,
        __index = function(all, resource)
            local place = target(resource)
            rawset(all, resource, place)
            return place
        end,
    })
end

for index, path in names do
    local place, name = resolve(path)
    if path == "exports" then
        place[name] = exports_of(index, table.find(names, "CallExport"))
    elseif path == "Wait" then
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
