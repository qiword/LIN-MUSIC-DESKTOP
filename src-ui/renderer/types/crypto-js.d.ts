declare module 'crypto-js' {
  interface WordArray {
    toString(encoder?: unknown): string
  }
  interface CryptoJSStatic {
    MD5(message: string): WordArray
  }
  const CryptoJS: CryptoJSStatic
  export default CryptoJS
}
