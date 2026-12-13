import { render } from 'solid-js/web';
import { ErrorBoundary } from 'solid-js';
import { errorMessage } from './model';
import { requestOpenAiSettingsInManager } from './api';
import { initializeTheme } from './theme';
import { initializeMotion } from './motion';
import { installDesktopShell } from './desktop';
import './tokens.css';
import { Spinner } from './ui';
import './styles.css';

initializeTheme();
initializeMotion();
installDesktopShell();

const params = new URLSearchParams(location.search);
const root = document.getElementById('root')!;

async function windowContent() {
  if (import.meta.env.DEV && params.get('design') === '1') {
    const { default: DesignReference } = await import('./DesignReference');
    return () => <DesignReference />;
  }
  if (params.get('viewer') === '1') {
    const { default: Viewer } = await import('./Viewer');
    return () => <Viewer onOpenAiSettings={() => void requestOpenAiSettingsInManager()} />;
  }
  const { default: App } = await import('./App');
  return () => <App />;
}

function failure(error: unknown) {
  return (
    <section class="app-failure" role="alert">
      <h1>无法显示 Lumen 窗口</h1>
      <p>请保留以下错误详情并重新打开应用。</p>
      <code>{errorMessage(error)}</code>
    </section>
  );
}

async function mountWindow() {
  const release = render(
    () => (
      <div class="workspace-loading app-loading" role="status">
        <Spinner /> 正在打开 Lumen…
      </div>
    ),
    root,
  );
  try {
    const content = await windowContent();
    release();
    render(() => <ErrorBoundary fallback={failure}>{content()}</ErrorBoundary>, root);
  } catch (error) {
    release();
    render(() => failure(error), root);
  }
}

void mountWindow();
