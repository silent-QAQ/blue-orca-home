// One local Cordis-style tool activation per request. No model-supplied module paths.
import { createInterface } from 'node:readline'
import { pathToFileURL } from 'node:url'
import { randomUUID } from 'node:crypto'
import { createRequire } from 'node:module'

const emit = process.stdout.write.bind(process.stdout)
console.log = console.info = console.debug = console.error
const input = createInterface({ input: process.stdin, crlfDelay: Infinity })
const { value: line } = await input[Symbol.asyncIterator]().next()
input.close()
const disposers = []
async function run({ plugins, allow, request }) {
  const tools = new Map()
  const validators = new Map()
  const registry = {
    register(tool) {
      if (!allow.includes(tool.name)) return () => {}
      if (tools.has(tool.name) || typeof tool.execute !== 'function' || tool.parameters?.type !== 'object' ||
          typeof tool.output?.render !== 'function' || tool.resolveHost || tool.host === 'bound' || tool.host === 'explicit') {
        throw Error('工具重复或需要完整 Harness 宿主：' + tool.name)
      }
      tools.set(tool.name, tool)
      return () => tools.delete(tool.name)
    },
    get: name => tools.get(name), getAll: () => [...tools.values()],
  }
  for (const { path, config = {} } of plugins) {
    const mod = await import(pathToFileURL(path).href)
    const plugin = mod.apply ? mod : mod.default
    const activate = typeof plugin === 'function' ? plugin : plugin?.apply
    const inject = plugin?.inject ?? mod.inject ?? []
    const required = Array.isArray(inject) ? inject : inject.required ?? Object.keys(inject).filter(k => k !== 'optional' && inject[k])
    if (typeof activate !== 'function' || !Array.isArray(required) || required.some(s => s !== 'tools')) {
      throw Error('需要其他宿主服务或缺少 apply，仅支持独立工具插件')
    }
    const api = createRequire(path).resolve('@deepseek-ai/dsh-tools')
    const { validateJsonSchemaValue, assertSupportedJsonSchema } = await import(pathToFileURL(api).href)
    const services = { ...registry, register(tool) {
      if (allow.includes(tool.name)) {
        assertSupportedJsonSchema(tool.parameters)
        assertSupportedJsonSchema(tool.output?.schema)
        validators.set(tool.name, validateJsonSchemaValue)
      }
      return registry.register(tool)
    } }
    const cleanup = await activate({ tools: services, effect(fn) {
      const dispose = fn()
      if (typeof dispose === 'function') disposers.push(dispose)
      return dispose
    } }, config)
    if (typeof cleanup === 'function') disposers.push(cleanup)
  }
  if (request.method === 'list_tools') {
    return { tools: [...tools.values()].map(({ name, description, parameters }) => ({ name, description, inputSchema: parameters })) }
  }
  const tool = tools.get(request.name)
  if (!tool || request.method !== 'call_tool') throw Error('工具未注册')
  const validate = validators.get(request.name)
  if (validate(tool.parameters, request.args).length) throw Error('参数不符合插件声明')
  const id = randomUUID()
  const exec = Object.freeze({ callId: id, rootCallId: id, name: tool.name, token: Symbol(),
    arguments: request.args, signal: AbortSignal.timeout(25000) })
  const value = await tool.execute(request.args, exec)
  if (validate(tool.output.schema, value).length) throw Error('返回值不符合插件声明')
  const content = await tool.output.render(request.args, value)
  if (!Array.isArray(content) || !content.every(b => b.type === 'text' && typeof b.text === 'string')) throw Error('只支持文本工具结果')
  return { content }
}
let reply
try { reply = { result: await run(JSON.parse(line)) } }
catch (error) { reply = { error: ['ERR_MODULE_NOT_FOUND', 'MODULE_NOT_FOUND'].includes(error.code) ? '找不到插件或依赖，请在插件目录安装依赖' : String(error.message).slice(0, 240) } }
finally { for (const dispose of disposers.reverse()) await dispose() }
emit(JSON.stringify(reply) + '\n', () => process.exit(0))
