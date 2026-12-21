// In the Tauri build, install window.electronAPI before anything uses it
import './platform/install'
import React from 'react'
import ReactDOM from 'react-dom/client'
import { HashRouter } from 'react-router-dom'
import App from './App'
import './index.css'

// Lets CSS make room for the macOS window buttons
document.documentElement.dataset.platform = window.electronAPI?.platform ?? ''

ReactDOM.createRoot(document.getElementById('root')!).render(
    <React.StrictMode>
        <HashRouter>
            <App />
        </HashRouter>
    </React.StrictMode>,
)
