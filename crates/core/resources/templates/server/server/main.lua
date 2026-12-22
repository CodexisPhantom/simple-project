-- What is stored under a key is still there when the resource or the server starts again.
local count = tonumber(GetResourceKvp("count")) or 0

RegisterCommand("count", function()
    count += 1
    SetResourceKvp("count", tostring(count))
    print(`counted to {count}`)
end)

exports("count", function(): number
    return count
end)
