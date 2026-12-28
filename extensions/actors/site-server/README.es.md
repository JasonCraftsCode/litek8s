# Servidor nativo para el sitio combinado de actores

[English](README.md) · [Configuración del verificador](../deploy/verifier.es.md)

Esta compilación opcional para Linux aloja la API de Kubernetes y el verificador del sitio en un solo proceso. Solo el administrador del servidor tiene las claves, el socket de control y el acceso al sistema anfitrión del verificador. El verificador comparte el espacio de memoria del servidor y se detiene con él. Incluya en las comparaciones sus hilos, las sondas temporales del sistema y la memoria del servidor. La compilación estándar de litek8s no depende de este paquete.

## Compilación y arranque

Desde la raíz del repositorio, compile una versión optimizada para el entorno de un solo nodo con IPv4 y crun integrados.

```sh
dev/cargo build --release --locked --manifest-path extensions/actors/site-server/Cargo.toml \
  --bin litek8s --target-dir target/actor-site
```

Use `target/actor-site/$(dev/cargo --print-target)/release/litek8s` y el archivo `litek8s-shim` del mismo directorio. Incluya en `PATH` los directorios habituales del sistema, entre ellos `/usr/sbin` y `/sbin`. Este ejecutable admite `apiserver` y `--version`. Use la CLI normal para los demás comandos.

1. Defina `LITEK8S_EGRESS_CONFIG` con la ruta de la configuración revisada del puente y `LITEK8S_ACTOR_VERIFIER=/etc/litek8s-actors-verifier/verifier.json` en el entorno del servidor. Arranque el servidor de la API con las opciones habituales del entorno de prueba. Si omite la segunda variable se desactiva la verificación integrada. Detenga el verificador independiente anterior antes de habilitar este. La CLI `site-verifier` ahora solo envía solicitudes de control del administrador.
2. Siga las [instrucciones del verificador](../deploy/verifier.es.md) con el PID y el SHA-256 reales del servidor del sitio. El administrador debe controlar la configuración y sus directorios superiores. Use un directorio privado (0700) y archivos privados (0600) propiedad del usuario del servidor. Instale primero todas las dependencias, los permisos RBAC y el webhook que deniega el acceso en caso de fallo. Publique `verifier.json` al final mediante un cambio de nombre atómico en ese directorio. No hace falta reiniciar el servidor.
3. Compruebe el socket de control y verifique pruebas firmadas vigentes de un Job protegido real. La disponibilidad del servidor de la API por sí sola no indica el estado del verificador. Sin un registro válido no se generan nuevas pruebas. Si hay un error de registro, se reintenta a los cinco segundos mientras las operaciones habituales de Kubernetes siguen disponibles.

## Vaciado o rotación

Bloquee el trabajo nuevo y espere a que terminen los Jobs activos antes de cambiar el registro. Elimine `verifier.json` para retirarlo. En su siguiente comprobación, el verificador elimina los permisos de admisión, detiene el webhook local e intenta borrar las pruebas publicadas. Mantenga la configuración del webhook que deniega el acceso en caso de fallo. Confirme que la admisión se ha detenido y espere a que caduquen las autorizaciones firmadas pendientes (hasta diez segundos desde la última emisión). Sustituya las dependencias y publique un registro privado nuevo mediante un cambio de nombre atómico. Vuelva a comprobar la asignación activa y las pruebas de denegación antes de reanudar el trabajo.
