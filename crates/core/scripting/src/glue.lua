-- Runs once in each new state, after the sandbox, and makes the functions of the host globals.
-- The wrapper is Luau so that what fails is raised as text, with the line that called.
local names, call, is_client = ...

local globals, error, type = _G, error, type
local select, setmetatable, rawset, tostring = select, setmetatable, rawset, tostring

local function settle(is_done, ...)
    if is_done then return ... end
    error((...), 3)
end

local yield = coroutine.yield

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

-- `Entity(id).state`, `Player(id).state` and `GlobalState` are tables without a field: reading one
-- asks the host. `state.fuel = 5` stays on this side, `state.fuel = { value = 5, replicated = true }`
-- does not, and `state.fuel = nil` clears it wherever it is.
local function states_of(get, set)
    local bags = setmetatable({}, { __mode = "k" })
    local state = {
        __index = function(self, key)
            return settle(call(get, bags[self], key))
        end,
        __newindex = function(self, key, value)
            local replicated = false
            if type(value) == "table" and value.replicated ~= nil then
                value, replicated = value.value, value.replicated
            end
            settle(call(set, bags[self], key, value, replicated))
        end,
        __metatable = "a state bag",
    }
    local function of(bag)
        local handle = setmetatable({}, state)
        bags[handle] = bag
        return handle
    end
    function globals.Entity(id)
        return { state = of({ kind = "entity", entity = id }) }
    end
    function globals.Player(id)
        return { state = of({ kind = "player", player = id }) }
    end
    globals.GlobalState = of({ kind = "global" })
end

-- `CreatePed` and `CreateVehicle` are one function of the host. The game of a player takes frames to
-- make something, and the thread waits for that; a server answers at once.
local function maker_of(kind, make, wait, ask)
    return function(request, ...)
        if type(request) == "table" and request.kind == nil then
            request = table.clone(request)
            request.kind = kind
        end
        if not is_client then return settle(call(make, request, ...)) end
        -- First, so that nothing is made where nothing can wait for it.
        settle(call(wait, 0))
        local ticket = settle(call(make, request, ...))
        while true do
            yield()
            local status = settle(call(ask, ticket))
            if status.kind == "ready" then return status.ready end
            if status.kind == "failed" then error(`game-unavailable: {status.failed}`, 2) end
            settle(call(wait, 0))
        end
    end
end

for index, name in names do
    if name == "exports" then
        globals[name] = exports_of(index, table.find(names, "CallExport"))
    elseif name == "CreatePed" then
        local wait, ask = table.find(names, "Wait"), table.find(names, "GetSpawnStatus")
        globals.CreatePed = maker_of("ped", index, wait, ask)
        globals.CreateVehicle = maker_of("vehicle", index, wait, ask)
    elseif name == "Wait" then
        -- The host noted when to go on. Only the thread itself can stop.
        globals[name] = function(...)
            settle(call(index, ...))
            yield()
        end
    else
        globals[name] = function(...)
            return settle(call(index, ...))
        end
    end
end
states_of(table.find(names, "GetStateBagValue"), table.find(names, "SetStateBagValue"))
