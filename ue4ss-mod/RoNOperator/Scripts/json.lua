-- Minimal, zero-dependency JSON encoder for Lua 5.4 (preserves full 64-bit integer precision).
local M = {}

local escape_map = {
    ["\\"] = "\\\\",
    ['"'] = '\\"',
    ["\b"] = "\\b",
    ["\f"] = "\\f",
    ["\n"] = "\\n",
    ["\r"] = "\\r",
    ["\t"] = "\\t",
}

local function escape_str(s)
    return (s:gsub('[%z\1-\31\\"]', function(c)
        return escape_map[c] or string.format("\\u%04x", c:byte())
    end))
end

local function is_array(t)
    local count = 0
    for k, _ in pairs(t) do
        if type(k) ~= "number" or math.floor(k) ~= k or k < 1 then
            return false
        end
        count = count + 1
    end
    return count == #t
end

local function encode_value(v)
    local tv = type(v)
    if v == nil then
        return "null"
    elseif tv == "boolean" then
        return v and "true" or "false"
    elseif tv == "number" then
        if v ~= v or v == math.huge or v == -math.huge then
            return "0"
        end
        if math.type and math.type(v) == "integer" then
            return string.format("%d", v)
        end
        return string.format("%.6g", v)
    elseif tv == "string" then
        return '"' .. escape_str(v) .. '"'
    elseif tv == "table" then
        if is_array(v) then
            local parts = {}
            for i = 1, #v do
                parts[i] = encode_value(v[i])
            end
            return "[" .. table.concat(parts, ",") .. "]"
        else
            local parts = {}
            for k, val in pairs(v) do
                if type(k) == "string" and val ~= nil then
                    parts[#parts + 1] = '"' .. escape_str(k) .. '":' .. encode_value(val)
                end
            end
            return "{" .. table.concat(parts, ",") .. "}"
        end
    end
    return "null"
end

function M.encode(val)
    return encode_value(val)
end

return M
