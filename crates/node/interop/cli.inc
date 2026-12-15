import { executable } from './platform.js';
export async function run(argv) { return native.cliRun([...argv], executable); }
