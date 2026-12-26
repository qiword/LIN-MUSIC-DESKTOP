// 桥接适配器：渲染进程对 Electron / 宿主调用的唯一出口。
//
// 对应 zenith-shell-app 的 `core/adapter/bridge.ts`。本仓库的「桥」有三条：
//   1. `ipcRenderer`（`@common/rendererIpc` 的 invoke/send/on/off）；
//   2. `window.lx.worker.*`（Worker + Comlink；自渲染下被 worker_shim 替换为
//      `__zenithHostInvoke("worker_main", ...)`）；
//   3. 其余 `window.lx.*`（apiInitPromise、isProd 等宿主注入项）。
//
// 这里只做「转发 + 类型」：不做可用性判断、不做返回值规整——那些归
// `core/capability/*` 门面。`views`/`components`/`store`/`core` 不应再直接
// `import '@renderer/utils/ipc'` 或写 `window.lx.worker.*`，一律通过 capability。

import { rendererSend, rendererInvoke, rendererOn, rendererOff } from '@common/rendererIpc'
import { WIN_MAIN_RENDERER_EVENT_NAME } from '@common/ipcNames'

export type RemoveListener = () => void

/** `ipcRenderer.invoke`。 */
export function bridgeInvoke<V>(name: string): Promise<V>
export function bridgeInvoke<V>(name: string, params: any): Promise<V>
export function bridgeInvoke<T, V>(name: string, params: T): Promise<V>
export async function bridgeInvoke<T, V>(name: string, params?: T): Promise<V> {
  return rendererInvoke(name, params) as Promise<V>
}

/** `ipcRenderer.send`（无返回值，不等回包）。 */
export function bridgeSend<T>(name: string, params?: T): void {
  rendererSend(name, params as T)
}

/** 订阅一条来自主进程/宿主的事件；返回取消订阅函数。 */
export function bridgeOn<T>(name: string, listener: LX.IpcRendererEventListenerParams<T>): RemoveListener {
  rendererOn(name, listener)
  return () => {
    rendererOff(name, listener)
  }
}

/** 取消一条事件订阅（与 `bridgeOn` 的返回函数等价，保留具名导出便于旧调用点迁移）。 */
export function bridgeOff(name: string, listener: (...args: any[]) => any): void {
  rendererOff(name, listener)
}

/** 订阅主进程 `on_config_change` 设置变更广播（`onSettingChanged` 的桥形）。 */
export function bridgeOnSettingChanged(listener: LX.IpcRendererEventListenerParams<Partial<LX.AppSetting>>): RemoveListener {
  rendererOn(WIN_MAIN_RENDERER_EVENT_NAME.on_config_change, listener)
  return () => {
    rendererOff(WIN_MAIN_RENDERER_EVENT_NAME.on_config_change, listener)
  }
}

/** 宿主注入的 `window.lx`（worker 之外的部分）。 */
export function hostLx(): typeof window.lx {
  return window.lx
}

/** `window.lx.worker`（Worker 代理；自渲染下由 worker_shim 注入）。 */
export function hostWorker(): LX.WorkerMainTypes & LX.WorkerDownloadTypes {
  return window.lx.worker as unknown as LX.WorkerMainTypes & LX.WorkerDownloadTypes
}

/** 把同步签名的方法类型转成返回 Promise 的形态（Comlink remote / worker_shim 都是异步）。 */
export type Promisify<T> = {
  [K in keyof T]: T[K] extends (...args: infer A) => infer R ? (...args: A) => Promise<Awaited<R>> : T[K]
}

/** worker.main 的桥：`window.lx.worker.main`（Promise 形态）。
 *
 * 自渲染下这个对象由 `worker_shim.js` 替换为 `__zenithHostInvoke("worker_main")`
 * 的桥；Electron 下是 Comlink 的 remote 代理。两者都是「方法名 → 返回 Promise」。
 */
export function workerMain(): Promisify<LX.WorkerMainTypes> {
  return window.lx.worker.main as unknown as Promisify<LX.WorkerMainTypes>
}

/** worker.download 的桥。 */
export function workerDownload(): Promisify<LX.WorkerDownloadTypes> {
  return window.lx.worker.download as unknown as Promisify<LX.WorkerDownloadTypes>
}
