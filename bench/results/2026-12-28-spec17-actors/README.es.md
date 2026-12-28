# Evidencia de validación de actores · 28 de diciembre de 2026

[English](README.md) · [Validación y límites](../../../docs/es/spec17-qualification.md) · [Paquete independiente](../../../extensions/actors/README.es.md)

Los ensayos usan instalaciones desechables. Cada medida corresponde a la compilación, el equipo y los controles indicados. No requieren acceso a producción, publicación pública ni servicios externos de notificación. Las instalaciones históricas, los ensayos con procesos y las mediciones de rendimiento cubren entornos diferentes. No agrupes sus tiempos ni los trates como estimaciones intercambiables.
El [índice de cambios](commits.tsv) enumera los 291 cambios de implementación y evidencia hasta `d6fd7792`, con identificadores completos, recuentos y archivos. Usa `git show <identificador>` desde el árbol de trabajo para revisar uno. El índice excluye la publicación de este informe y sus propias sumas.

**Criterio para las mediciones.** Usa únicamente versiones optimizadas verificadas de todos los binarios. Los registros de desarrollo, sin optimizar o sin perfil comprobado solo documentan el comportamiento funcional. Esto incluye la muestra en reposo de `97cf0c6f`, [supervisión](oversight-linux-arm64.json) y las [compilaciones del núcleo](core-darwin-arm64.json). El objetivo de 64 MiB del sitio completo sigue sin evaluar.

| Pregunta | Evidencia | Alcance |
| --- | --- | --- |
| ¿Qué se ejecutó en conjunto? | [Recuentos y cinco ensayos con procesos](tests.json), [sumas de los archivos fuente](sources.sha256) | macOS arm64. El manifiesto fija los 248 archivos del paquete distintos de Markdown en `90ebbbd4`. La puerta de enlace real, el análisis estático con todas las funciones y las pruebas locales de la máquina virtual usaron `82a51777`. |
| ¿Qué se probó en Kubernetes? | [Gestión](fedora/live/summary.json), [ejecución](fedora/97cf0c6f/live/post-revoke.txt), [Helm](fedora/97cf0c6f/live/helm-exercise.txt), [muestra en reposo](fedora/97cf0c6f/live/idle.txt) | Fedora x86_64 en sitios aislados distintos. La muestra mezcla versiones optimizadas y de desarrollo. Se excluye del análisis de memoria y rendimiento. El ejecutor anterior registró como bloqueadas las salidas cuya observación final llegó tarde. |
| ¿Cuánto costó la gestión? | [Linux arm64](linux-arm64/README.es.md) | Tres ensayos de 15 minutos en una máquina invitada. El coordinador en reposo por sí solo superó el objetivo de ensayo de 16 MiB. |
| ¿Cuánto tardaron las autorizaciones locales? | [macOS](accounting-darwin-arm64.json), [Linux](linux-arm64/accounting.json) | Confirmaciones en SQLite, liquidación y proveedor directo independiente. Excluye el coste de HTTP y del Job. |
| ¿Qué añadió el acceso HTTP protegido? | [Comparación en macOS y fallos anteriores](gateway-darwin-arm64.json) | Cada solicitud usa una orden independiente ya aprobada. Las observaciones del Job son sintéticas. El servidor directo en Rust solo se usa en pruebas. |
| ¿Y las integraciones opcionales? | [Identidad](identity/README.es.md), [PostgreSQL](postgres-darwin-arm64.json), [emisor de notificaciones](notifications-linux-arm64.json), [KVM](fedora/73ff7d10/resources.json) | Son configuraciones separadas. El emisor usa recibos locales. Las pruebas de recursos de KVM miden máquinas invitadas individuales sin conexión. |

## Pruebas complementarias

La [ejecución integrada final](final.json) y su [inventario de fuentes](final-sources.sha256) corresponden a `dffd0594`. Incluyen una regresión de Git y dos pruebas del ejemplo de políticas. En Linux una copia privada de Git devolvió dos veces `ETXTBSY` durante el arranque en paralelo. El arreglo comprueba de nuevo el resumen del binario y solo reintenta si el sistema operativo rechazó el inicio antes de ejecutar Git. Conserva los [fallos anteriores](fedora/956f931d/checks.json) y los [resultados en arm64](checks-linux-arm64.json).

Las [pruebas de transporte](../../../extensions/actors/trials/runner-client/README.es.md) usan una API sintética de Jobs. En [Linux arm64](runner-linux-arm64.json) las 12 solicitudes usaron una conexión TLS con kube-rs y 12 con Hyper. Las medianas de PSS fueron 5620 y 3640 KiB respectivamente. Las compilaciones simultáneas pueden afectar a los tiempos. Las cifras excluyen el ejecutor completo.

La [repetición de Fedora](fedora/956f931d/live/verified-drain.txt) comprobó la limpieza en una máquina desechable. La [actualización](fedora/956f931d/lifecycle.json) y los [tres ensayos de gestión](fedora/956f931d/management/summary.json) usaron otra máquina sin red externa. Los informes largos de [Agentgateway](fedora/841f96a1/load-gateway.json) y [Rust](fedora/841f96a1/load-direct.json) provienen de la versión `841f96a1`. La [comprobación posterior](fedora/90ebbbd4/checks.json) incluyó 15 pruebas del conector y ensayos cortos.

El [control final de Fedora](fedora/d637a1a7/checks.json) confirmó la corrección de Git en tres repeticiones de 12 pruebas. La [comparación de clientes](fedora/d637a1a7/runner-linux.json) reprodujo el uso de una y doce conexiones TLS. El [ensayo de políticas en x86_64](fedora/d637a1a7/policy-linux.json) registró 11 180 KiB de PSS mediana durante 60 segundos con ambos catálogos cargados. En [Linux arm64](policy-linux-arm64.json) la mediana fue de 8048 KiB durante 300 segundos. En cada arquitectura el ejemplo hizo 30 recargas y comprobó 3800 permisos y 3800 denegaciones por motor. En arm64 la primera prueba no pudo evaluar Cedar en el hilo inicial de musl. La repetición usó la misma pila de 8 MiB que el coordinador. Consulta el [método de medición](../../../extensions/actors/policies/README.es.md).

## Verificación y reproducción

Desde la raíz del repositorio comprueba por separado la evidencia y el archivo de fuentes correspondiente. La suma local detecta cambios. Para los artefactos publicados [verifica también la procedencia firmada](../../../extensions/actors/README.es.md#empaquetado).

```sh
root=$PWD
results=bench/results/2026-12-28-spec17-actors
(cd "$results" && shasum -a 256 -c SHA256SUMS)
archive=$(mktemp -d)
git archive 90ebbbd4 extensions/actors | tar -xf - -C "$archive"
(cd "$archive/extensions/actors" && shasum -a 256 -c "$root/$results/sources.sha256")
final=$(mktemp -d)
git archive dffd0594 extensions/actors | tar -xf - -C "$final"
(cd "$final/extensions/actors" && shasum -a 256 -c "$root/$results/final-sources.sha256")
(cd extensions/actors && ci/check.sh)
```

El ensayo largo requiere el [binario fijado y los requisitos locales](../../../extensions/actors/gateway/README.es.md). Asigna a `ACTORS_AGENTGATEWAY` la ruta absoluta del ejecutable verificado. Ejecuta los dos servidores de forma sucesiva en un entorno desechable. Una respuesta fallida hace fallar el ensayo. No se repite una entrega incierta para suplir una muestra ausente.

```sh
export ACTORS_AGENTGATEWAY
export ACTORS_LOAD=five-minutes
unset ACTORS_LOAD_LISTENER
for route in upstream direct-rust-test; do
  if [ "$route" = direct-rust-test ]; then export ACTORS_LOAD_LISTENER=$route; fi
  dev/cargo test --release --locked --manifest-path extensions/actors/Cargo.toml \
    --features agentgateway-trial --test connector \
    throughput::protected_write_and_direct_inventory -- --exact --nocapture || exit 1
done
```

Con OpenSSL 3 o posterior ejecuta el verificador sin red. Comprueba el inventario y las firmas históricas de la receta, los límites y el candidato Git. Los tres informes deben mantener deshabilitadas la autorización de publicación y la validación del sitio.

```sh
python3 -IB "$results/verify.py" --openssl "$(command -v openssl)"
```
