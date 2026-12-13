import { errorMessage } from './model';

export interface StorageErrorPresentation {
  summary: string;
  details?: string;
}

/** Diagnostics can include an echoed request. Never render tokens, URL userinfo
 * or the credentials currently being edited, even in the collapsed details. */
export function safeStorageMessage(error: unknown, secrets: string[] = []): string {
  let text = errorMessage(error)
    .trim()
    .replace(/(https?:\/\/)[^/\s?#@]+@/gi, '$1[已隐藏]@')
    .replace(/(https?:\/\/[^\s?#]+)[?#][^\s]*/gi, '$1')
    .replace(/(authorization\s*:\s*)[^\r\n]+/gi, '$1[已隐藏]')
    .replace(
      /(["']?(?:password|access[_-]?key|secret[_-]?key|session[_-]?token|username)["']?\s*[:=]\s*)(?:"[^"]*"|'[^']*'|[^\s,;]+)/gi,
      '$1[已隐藏]',
    );
  for (const secret of secrets.filter(Boolean).sort((a, b) => b.length - a.length)) {
    text = text.replaceAll(secret, '[已隐藏]');
    // A malformed surrogate must not make the error handler throw or expose the
    // unredacted response. Query encoders may also use "+" instead of "%20".
    const encoded = new URLSearchParams({ value: secret }).toString().slice('value='.length);
    text = text
      .replaceAll(encoded, '[已隐藏]')
      .replaceAll(encoded.replaceAll('+', '%20'), '[已隐藏]');
    try {
      text = text.replaceAll(encodeURIComponent(secret), '[已隐藏]');
    } catch {
      return '存储请求未完成。请检查输入的凭据后重试。';
    }
  }
  return text;
}

/** Keep transport diagnostics available without making a stack trace the primary instruction. */
export function storageErrorPresentation(error: unknown): StorageErrorPresentation {
  const raw = safeStorageMessage(error);
  let summary: string;
  if (/E_CONFIRM_ACCOUNT/i.test(raw))
    summary = '旧连接没有可核对的账号记录。只有确认登录的是原账号，才能继续使用已有图片库。';
  else if (/Cannot change the account of a linked library|Credentials do not match the linked storage account/i.test(raw))
    summary = '已有图片库使用此连接。请继续使用原账号或原访问密钥，以免把旧照片和编辑关联到其他账号。';
  else if (/Storage location (?:already exists|changed)/i.test(raw))
    summary = '该位置已存在或连接设置已更改。请关闭窗口，刷新“位置”后打开已有连接的设置。';
  else if (
    /certificate.*(?:fingerprint|pin).*(?:mismatch|changed)|certificate.*differs.*fingerprint|fingerprint.*(?:mismatch|match)|pinned.*(?:mismatch|match)/i.test(
      raw,
    )
  )
    summary = '设备证书与已信任的指纹不同。请在连接设置中重新读取证书，核对设备指纹后再确认。';
  else if (
    /UnknownIssuer|unknown issuer|self[- ]signed|unable to get local issuer|untrusted.*certificate/i.test(
      raw,
    )
  )
    summary =
      '无法验证设备证书。如果这是你的 NAS，请在连接设置中选择“信任此设备证书”，读取并核对指纹后保存。';
  else if (
    /certificate.*(?:expired|notvalidyet)|cert(?:ificate)?expired|not valid (?:before|after)|invalid peer certificate.*expired/i.test(
      raw,
    )
  )
    summary = '设备证书已过期或尚未生效。请检查本机时间，并更新设备证书后重试。';
  else if (/NotValidForName|hostname mismatch|certificate.*name.*mismatch/i.test(raw))
    summary =
      '连接地址与设备证书名称不匹配。请检查地址；若这是你的设备，可在连接设置中核对并信任其具体证书。';
  else if (
    /credentials?.*(?:are missing|missing|not found)|saved credentials were not found|credential record is unreadable|enter (?:the )?credentials again/i.test(
      raw,
    )
  )
    summary =
      '此连接没有可用的登录信息。请打开连接设置重新输入账号与密码或访问密钥，勾选“将凭据保存到系统安全存储”可在重启后继续使用。';
  else if (
    /\b401\b|Unauthorized|InvalidAccessKeyId|SignatureDoesNotMatch|authentication (?:failed|failure)/i.test(
      raw,
    )
  )
    summary = '账号认证失败。请在连接设置中核对用户名、密码或访问密钥，再测试连接。';
  else if (/\b403\b|Forbidden|AccessDenied/i.test(raw))
    summary = '服务器拒绝访问此目录。请检查账号的目录或存储桶权限，以及连接中的根目录设置。';
  else if (
    /(?:credential[- ]store|credential store|keyring|keychain).*(?:locked|unavailable)|cannot (?:save credentials securely|update saved credentials|remove saved credentials|verify the credential-store)/i.test(
      raw,
    )
  )
    summary =
      '系统凭据库已锁定或暂时不可用。请先解锁系统凭据库后重试；也可在连接设置中取消系统保存，仅在本次会话使用。';
  else if (/connection refused|ConnectError|actively refused|连接被拒绝/i.test(raw))
    summary =
      '无法连接到设备。请确认设备已开机、地址与端口正确，并已启用对应的 WebDAV 或 S3 服务。';
  else if (/timed? ?out|timeout|deadline has elapsed/i.test(raw))
    summary = '连接超时。请检查网络、设备地址与服务状态后重试。';
  else if (/dns error|failed to lookup|name or service not known|No such host/i.test(raw))
    summary = '无法找到设备地址。请检查域名，或使用设备在局域网中的 IP 地址。';
  else if (
    /limited to LAN addresses|requires a LAN (?:HTTPS )?endpoint|approved LAN addresses/i.test(raw)
  )
    summary =
      '明文 HTTP 与设备证书信任仅支持本机、局域网（192.168.x.x / 10.x.x.x）及组网内网（100.64.x.x–100.127.x.x）地址。';
  else if (/Cannot resolve the LAN endpoint/i.test(raw))
    summary = '无法解析该服务端地址。请检查主机名，或改用设备 IP 地址。';
  else if (/\b404\b|Not Found/i.test(raw))
    summary = '未找到目标目录（404）。请核对服务端地址、端口与根目录路径是否正确。';
  else if (/\b405\b|Method Not Allowed/i.test(raw))
    summary =
      '服务器不支持该目录访问方式（405）。请确认 NAS 已开启 WebDAV 服务并填写了正确的端口与路径。';
  else if (
    /HTTP 5\d\d|Internal Server Error|Bad Gateway|Service Unavailable|Gateway Timeout/i.test(raw)
  )
    summary = '存储服务端返回错误。请稍后重试，或检查 NAS 上的 WebDAV / S3 服务状态。';
  else if (/TLS server did not provide a certificate|Invalid TLS certificate/i.test(raw))
    summary = '服务端未返回有效的 HTTPS 证书。请确认该端口提供的是 HTTPS 服务，或改用 HTTP 端口。';
  else if (/hard.?links?|hard_link|cannot safely publish without replacement/i.test(raw))
    summary = '目标目录无法安全保存副本。请选择支持无覆盖写入的目录后重试。';
  else if (/[\u3400-\u9fff]/.test(raw) && raw.length <= 220 && !raw.includes('\n'))
    return { summary: raw };
  else summary = '存储操作未完成。请检查连接设置与文件访问权限后重试；具体原因可展开错误详情查看。';
  return { summary, details: raw };
}
