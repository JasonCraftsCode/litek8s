# Especificación 17 · Pruebas con versiones optimizadas

[English](README.md) · [Linux arm64](linux-arm64/README.es.md) · [Fedora x86_64 · 512 MiB](linux-amd64/small/README.es.md) · [Fedora x86_64 · Jobs](linux-amd64/jobs/README.es.md)

Los [objetivos de la especificación 17a](../../../docs/es/specs/17a-actor-implementation.md) asignan 64 MiB al coordinador, el ejecutor, el conector y la puerta de enlace completa. El despliegue protegido también requiere un puente de firma y un verificador independiente. Para dimensionar la extensión se usa la cifra de seis procesos y, si se incluye el inventario sintético, la de siete. Agentgateway se cuenta una sola vez.

Todas las mediciones exigen compilaciones de distribución optimizadas. La revisión `0abdafee602187344a9c127e8ed54c764b5a95d2` tiene el árbol de actores `264c961c522f17e162e479be269002688750abf3`. Se excluye la muestra anterior que mezclaba compilaciones. Ninguna medición sin optimizar forma parte del informe.

## Interpretación

La memoria corresponde al tamaño proporcional residente (PSS). En cada ensayo se suman los procesos en cada instante y se toma la mediana de las 301 sumas. Las tablas muestran la mediana de las tres medianas de ensayo. Las medianas por función pueden sumar una cantidad diferente. La CPU incluye los procesos hijos terminados y se expresa como porcentaje de un núcleo. Cada instalación tiene dos ventanas de cinco minutos separadas por la carga y la limpieza. La segunda conserva los servicios instalados.

Las pruebas de carga se ejecutan por separado. Cada ronda programada de cinco minutos envía 3000 operaciones a 10/s. Cada percentil es la mediana de los tres percentiles por ensayo. Un cliente independiente de inventario mide el coste de la aplicación. El receptor directo en Rust solo se usa en las pruebas comparativas. La prueba de contabilidad mide autorizaciones y confirmaciones locales de SQLite. Ninguna de estas pruebas mide la latencia del arranque de un Job.

## Comprobación de resultados

Desde la raíz del repositorio con Python 3 y la biblioteca estándar, ejecutar el siguiente comando.

```sh
python3 -IB bench/results/2026-12-28-spec17-release/verify.py
```

El [verificador sin conexión](verify.py) comprueba el [inventario de archivos](SHA256SUMS) y vuelve a calcular los resultados. La comprobación de las muestras guardadas no requiere credenciales ni un clúster en marcha. Las comprobaciones confirman la coherencia interna. No pueden recrear de forma independiente el entorno original ni calcular las huellas de ejecutables que ya no están en ejecución.
