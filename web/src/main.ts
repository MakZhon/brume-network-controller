import { mount } from 'svelte'
import '@fontsource-variable/inter'
import App from './App.svelte'
import Observation from './probe/Observation.svelte'

mount(document.documentElement.hasAttribute('data-probe-live') ? Observation : App,
  { target: document.getElementById('app')! })
